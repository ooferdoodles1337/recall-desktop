use std::sync::Arc;
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager};

use crate::{
    catalog::CatalogRepository,
    database::Database,
    embed::{batch::EmbeddingBatchCoordinator, CredentialService},
    error::{RecallError, Result},
    index::IndexingCoordinator,
    monitor::SourceMonitor,
    search::SearchService,
};

pub struct AppState {
    pub catalog: Arc<CatalogRepository>,
    pub credentials: Arc<CredentialService>,
    pub search: Arc<SearchService>,
    pub indexer: Arc<IndexingCoordinator>,
    pub batches: Arc<EmbeddingBatchCoordinator>,
    pub monitor: Arc<SourceMonitor>,
    pub media_runtime: crate::media::MediaRuntimeInfo,
}

impl AppState {
    pub fn new(app: &AppHandle) -> Result<Self> {
        let startup_started = Instant::now();
        let directory = app.path().app_local_data_dir().map_err(|error| {
            RecallError::Internal(format!("could not resolve app data directory: {error}"))
        })?;
        std::fs::create_dir_all(&directory)?;
        std::fs::create_dir_all(directory.join("thumbnails"))?;
        let resource_directory = app.path().resource_dir().ok();
        let packaged_vector = resource_directory
            .as_deref()
            .map(|path| path.join("binaries").join("vector.dll"))
            .filter(|path| path.is_file());
        let database_started = Instant::now();
        let database = Arc::new(match packaged_vector {
            Some(extension) => {
                Database::open_with_vector_extension(directory.join("recall.sqlite3"), extension)?
            }
            None => Database::open(directory.join("recall.sqlite3"))?,
        });
        tracing::info!(
            elapsed_ms = database_started.elapsed().as_millis(),
            embedding_dimensions = database.embedding_dimensions(),
            "catalog database initialized"
        );
        let catalog = Arc::new(CatalogRepository::new(database.clone()));
        if let Err(error) = catalog.rebuild_vector_indexes() {
            tracing::warn!(error = %error, "could not refresh vector acceleration at startup; exact search remains available");
        }
        let credentials_started = Instant::now();
        tracing::debug!("credential service startup stage started");
        let credentials = Arc::new(CredentialService::new(
            &directory,
            database.embedding_dimensions_handle(),
            catalog.clone(),
        )?);
        tracing::debug!(
            elapsed_ms = credentials_started.elapsed().as_millis(),
            "credential service initialized"
        );
        let search = Arc::new(SearchService::new(catalog.clone(), credentials.clone()));
        let batches = Arc::new(EmbeddingBatchCoordinator::new(
            catalog.clone(),
            credentials.clone(),
            directory.join("embedding-batches"),
        )?);
        let uncertain_batches = batches.recover_interrupted_submissions()?;
        if uncertain_batches > 0 {
            tracing::warn!(
                uncertain_batches,
                "embedding batch submissions require reconciliation"
            );
        }
        let batch_recovery = batches.clone();
        let batch_events = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
            loop {
                interval.tick().await;
                match batch_recovery.reconcile_once().await {
                    Ok(updated) if updated > 0 => {
                        tracing::info!(updated, "embedding batch recovery reconciled jobs");
                        let _ = batch_events.emit("embedding-batches://updated", updated);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(error = %error, "embedding batch recovery deferred")
                    }
                }
            }
        });
        let ffmpeg_path = crate::media::resolve_ffmpeg(resource_directory.as_deref());
        let media_runtime =
            crate::media::media_runtime_info(ffmpeg_path.as_deref(), resource_directory.as_deref());
        match ffmpeg_path.as_deref() {
            None => tracing::warn!(
                "FFmpeg is unavailable; video/audio, animated-image embeddings, HEIC/HEIF and AVIF will be reported as unsupported"
            ),
            Some(path) if !crate::media::ffprobe_is_available(path) => tracing::warn!(
                ffmpeg = %path.display(),
                "FFprobe was not found beside FFmpeg; video dimensions and duration may be unavailable"
            ),
            Some(_) => {}
        }
        let verified_ffmpeg_path = media_runtime.available.then_some(ffmpeg_path).flatten();
        let indexer = Arc::new(IndexingCoordinator::new(
            catalog.clone(),
            credentials.clone(),
            directory.join("thumbnails"),
            verified_ffmpeg_path,
            batches.clone(),
        ));
        let monitor_started = Instant::now();
        let sources = catalog.list_sources()?;
        let source_count = sources.len();
        let monitor = SourceMonitor::new(app.clone(), indexer.clone(), &sources)?;
        tracing::info!(
            elapsed_ms = startup_started.elapsed().as_millis(),
            monitor_elapsed_ms = monitor_started.elapsed().as_millis(),
            source_count,
            "application services initialized"
        );
        Ok(Self {
            catalog,
            credentials,
            search,
            indexer,
            batches,
            monitor,
            media_runtime,
        })
    }
}
