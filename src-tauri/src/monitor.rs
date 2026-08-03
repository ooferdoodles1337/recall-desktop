use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tauri::AppHandle;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{
    catalog::CatalogRepository,
    domain::Source,
    error::{RecallError, Result},
    index::IndexingCoordinator,
};

const EVENT_DEBOUNCE: Duration = Duration::from_secs(2);
const RECONCILE_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// Keeps OS watcher behavior deliberately small: events are hints that schedule
/// the same authoritative reconciliation used by Scan now.
pub struct SourceMonitor {
    watcher: Mutex<RecommendedWatcher>,
    roots: Arc<Mutex<HashMap<Uuid, PathBuf>>>,
    catalog: Arc<CatalogRepository>,
}

impl SourceMonitor {
    pub fn new(
        app: AppHandle,
        indexer: Arc<IndexingCoordinator>,
        sources: &[Source],
    ) -> Result<Arc<Self>> {
        let roots = Arc::new(Mutex::new(HashMap::<Uuid, PathBuf>::new()));
        let callback_roots = roots.clone();
        let (changes, mut receiver) = mpsc::unbounded_channel::<Uuid>();
        let callback_changes = changes.clone();
        let watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            let roots = callback_roots.lock().expect("source roots poisoned");
            match result {
                Ok(event) if event.paths.is_empty() => {
                    for id in roots.keys() {
                        let _ = callback_changes.send(*id);
                    }
                }
                Ok(event) => {
                    for (id, root) in roots.iter() {
                        if event
                            .paths
                            .iter()
                            .any(|path| path.starts_with(root) || root.starts_with(path))
                        {
                            let _ = callback_changes.send(*id);
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(error = %error, "filesystem watcher requested reconciliation");
                    for id in roots.keys() {
                        let _ = callback_changes.send(*id);
                    }
                }
            }
        })
        .map_err(|error| {
            RecallError::Internal(format!("could not create source watcher: {error}"))
        })?;

        let monitor = Arc::new(Self {
            watcher: Mutex::new(watcher),
            roots,
            catalog: indexer.catalog_handle(),
        });
        for source in sources {
            if let Err(error) = monitor.watch_source(source) {
                tracing::warn!(source_id = %source.id, error = %error,
                    "source is currently unavailable to the filesystem watcher");
                indexer.catalog().record_source_monitor_error(
                    source.id,
                    "Live monitoring is unavailable; Recall will reconcile this source periodically",
                    !source.root_path.is_dir(),
                )?;
            }
        }

        let task_monitor = monitor.clone();
        tauri::async_runtime::spawn(async move {
            let mut pending = HashMap::<Uuid, tokio::time::Instant>::new();
            let mut poll = tokio::time::interval(Duration::from_millis(500));
            poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            poll.tick().await;
            let mut reconcile = tokio::time::interval(RECONCILE_INTERVAL);
            reconcile.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            reconcile.tick().await;

            loop {
                tokio::select! {
                    Some(source_id) = receiver.recv() => {
                        pending.insert(source_id, tokio::time::Instant::now() + EVENT_DEBOUNCE);
                    }
                    _ = poll.tick() => {
                        let now = tokio::time::Instant::now();
                        let due = pending.iter()
                            .filter_map(|(id, deadline)| (*deadline <= now).then_some(*id))
                            .collect::<Vec<_>>();
                        for source_id in due {
                            pending.remove(&source_id);
                            if indexer.catalog().source_has_running_operation(source_id).unwrap_or(false) {
                                pending.insert(source_id, now + EVENT_DEBOUNCE);
                                continue;
                            }
                            if let Err(error) = indexer.start(app.clone(), source_id).await {
                                tracing::debug!(source_id = %source_id, error = %error,
                                    "deferred watcher reconciliation could not start");
                            }
                        }
                    }
                    _ = reconcile.tick() => {
                        let sources = indexer.catalog().list_sources().unwrap_or_default();
                        for source in &sources {
                            if source.root_path.is_dir() && !source.watch_active {
                                if let Err(error) = task_monitor.watch_source(source) {
                                    tracing::debug!(source_id = %source.id, error = %error,
                                        "source watcher recovery deferred");
                                }
                            }
                        }
                        let ids = sources.into_iter().map(|source| source.id).collect::<Vec<_>>();
                        let deadline = tokio::time::Instant::now() + EVENT_DEBOUNCE;
                        for id in ids {
                            pending.insert(id, deadline);
                        }
                    }
                    else => break,
                }
            }
        });

        Ok(monitor)
    }

    pub fn watch_source(&self, source: &Source) -> Result<()> {
        self.roots
            .lock()
            .expect("source roots poisoned")
            .insert(source.id, source.root_path.clone());
        self.watcher
            .lock()
            .expect("source watcher poisoned")
            .watch(&source.root_path, RecursiveMode::Recursive)
            .map_err(|error| {
                RecallError::Internal(format!("could not monitor source {}: {error}", source.id))
            })?;
        self.catalog.set_source_watch_active(source.id, true)
    }

    pub fn unwatch_source(&self, source_id: Uuid, path: &Path) {
        self.roots
            .lock()
            .expect("source roots poisoned")
            .remove(&source_id);
        let _ = self.catalog.set_source_watch_active(source_id, false);
        if let Err(error) = self
            .watcher
            .lock()
            .expect("source watcher poisoned")
            .unwatch(path)
        {
            tracing::debug!(source_id = %source_id, error = %error, "source watch was already absent");
        }
    }
}
