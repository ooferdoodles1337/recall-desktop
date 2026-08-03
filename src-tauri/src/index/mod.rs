use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

use async_trait::async_trait;
use tauri::{AppHandle, Emitter};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    catalog::{CatalogAnalysis, CatalogRepository, EmbeddingUnitInput},
    config::{
        media_preparation_concurrency, ASYNC_BATCH_INTERACTIVE_PREFIX, ASYNC_BATCH_MIN_ASSETS,
        ASYNC_JSONL_MIN_REQUESTS, ASYNC_METADATA_BATCH_REQUESTS, MAX_CONCURRENT_INDEX_ITEMS,
    },
    domain::{
        EmbeddingKind, EmbeddingTransform, IndexStatus, MediaItem, Operation, OperationStatus,
        Source,
    },
    embed::{
        batch::{AsyncMetadataEmbeddingInput, EmbeddingBatchCoordinator},
        BatchingEmbeddingProvider, CredentialService, Embedding, EmbeddingProvider,
    },
    error::{RecallError, Result},
    media,
};

pub struct IndexingCoordinator {
    catalog: Arc<CatalogRepository>,
    credentials: Arc<CredentialService>,
    thumbnail_directory: PathBuf,
    ffmpeg_path: Option<PathBuf>,
    batches: Arc<EmbeddingBatchCoordinator>,
    cancellations: Mutex<HashMap<Uuid, CancellationToken>>,
}

impl IndexingCoordinator {
    pub fn new(
        catalog: Arc<CatalogRepository>,
        credentials: Arc<CredentialService>,
        thumbnail_directory: PathBuf,
        ffmpeg_path: Option<PathBuf>,
        batches: Arc<EmbeddingBatchCoordinator>,
    ) -> Self {
        Self {
            catalog,
            credentials,
            thumbnail_directory,
            ffmpeg_path,
            batches,
            cancellations: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn catalog(&self) -> &CatalogRepository {
        &self.catalog
    }

    pub(crate) fn catalog_handle(&self) -> Arc<CatalogRepository> {
        self.catalog.clone()
    }

    pub async fn start(self: &Arc<Self>, app: AppHandle, source_id: Uuid) -> Result<Operation> {
        if let Some(operation) = self.catalog.active_operation_for_source(source_id)? {
            self.catalog.request_index_follow_up(operation.id)?;
            return Ok(operation);
        }
        let source = self.catalog.get_source(source_id)?;
        if self.catalog.lane_paused("local")? {
            return Err(RecallError::InvalidInput("Local indexing is paused".into()));
        }
        if source.indexing_paused {
            return Err(RecallError::InvalidInput(
                "Indexing is paused for this source".into(),
            ));
        }
        self.catalog.retire_queued_index_jobs(source_id)?;
        let direct_provider: Arc<dyn EmbeddingProvider> =
            if self.catalog.lane_paused("embedding")? {
                Arc::new(DeferredEmbeddingProvider)
            } else {
                match self.credentials.provider().await {
                    Ok(provider) => Arc::new(provider),
                    Err(RecallError::Authentication(_)) => Arc::new(DeferredEmbeddingProvider),
                    Err(error) => return Err(error),
                }
            };
        let provider: Arc<dyn EmbeddingProvider> =
            Arc::new(BatchingEmbeddingProvider::new(direct_provider));
        let operation = self.catalog.create_operation(source_id, "scan")?;
        self.catalog.begin_index_job(operation.id, source_id)?;
        tracing::info!(
            operation_id = %operation.id,
            source_id = %source_id,
            "indexing operation queued"
        );
        let cancellation = CancellationToken::new();
        self.cancellations
            .lock()
            .expect("cancellation map poisoned")
            .insert(operation.id, cancellation.clone());
        let coordinator = self.clone();
        let operation_id = operation.id;
        let source_id = source.id;
        tauri::async_runtime::spawn(async move {
            let operation_started = Instant::now();
            let result = coordinator
                .run(app.clone(), source, operation_id, provider, cancellation)
                .await;
            let vector_started = Instant::now();
            if let Err(error) = coordinator.catalog.rebuild_vector_indexes() {
                tracing::warn!(operation_id = %operation_id, error = %error, "could not refresh sqlite-vector acceleration; exact search remains available");
            } else {
                tracing::info!(
                    operation_id = %operation_id,
                    elapsed_ms = vector_started.elapsed().as_millis(),
                    "vector indexes refreshed after indexing"
                );
            }
            if let Err(error) = result {
                tracing::error!(
                    operation_id = %operation_id,
                    elapsed_ms = operation_started.elapsed().as_millis(),
                    error = %error,
                    "index operation failed"
                );
                if let Ok(failed) = coordinator.catalog.finish_operation(
                    operation_id,
                    OperationStatus::Failed,
                    Some(&error.public_message()),
                ) {
                    let _ = app.emit("operation://failed", failed);
                }
                let _ = app.emit("catalog://source-reconciled", source_id);
            } else {
                tracing::info!(
                    operation_id = %operation_id,
                    source_id = %source_id,
                    elapsed_ms = operation_started.elapsed().as_millis(),
                    "index operation task finished"
                );
            }
            if let Err(error) = coordinator.catalog.sync_index_job(operation_id) {
                tracing::warn!(operation_id = %operation_id, error = %error,
                    "could not persist final indexing job state");
            }
            coordinator
                .cancellations
                .lock()
                .expect("cancellation map poisoned")
                .remove(&operation_id);
        });
        Ok(operation)
    }

    pub fn cancel(&self, operation_id: Uuid) -> Result<()> {
        let cancellations = self
            .cancellations
            .lock()
            .expect("cancellation map poisoned");
        let cancellation = cancellations
            .get(&operation_id)
            .ok_or_else(|| RecallError::NotFound(format!("active operation {operation_id}")))?;
        cancellation.cancel();
        Ok(())
    }

    async fn run(
        &self,
        app: AppHandle,
        source: Source,
        operation_id: Uuid,
        provider: Arc<dyn EmbeddingProvider>,
        cancellation: CancellationToken,
    ) -> Result<()> {
        let scan_started = Instant::now();
        tracing::info!(operation_id = %operation_id, source_id = %source.id, "source scan started");
        let root = source.root_path.clone();
        let scan_generation = self.catalog.begin_source_scan(source.id)?;
        let known = self.catalog.source_fingerprints(source.id)?;
        let known_count = known.len();
        let discovery_started = Instant::now();
        let discovery_cancellation = cancellation.clone();
        let discovered = tokio::task::spawn_blocking(move || {
            media::discover_with_known(&root, &discovery_cancellation, &known)
        })
        .await
        .map_err(|error| RecallError::Internal(format!("scan task failed: {error}")))?;
        let candidate_count = discovered.candidates.len();
        let discovery_failures = discovered
            .candidates
            .iter()
            .filter(|candidate| candidate.is_err())
            .count();
        tracing::info!(
            operation_id = %operation_id,
            elapsed_ms = discovery_started.elapsed().as_millis(),
            known_count,
            candidate_count,
            discovery_failures,
            complete = discovered.complete,
            "media discovery completed"
        );
        if cancellation.is_cancelled() {
            let canceled =
                self.catalog
                    .finish_operation(operation_id, OperationStatus::Canceled, None)?;
            let _ = app.emit("operation://completed", canceled);
            return Ok(());
        }
        let discovery_complete = discovered.complete;
        let operation = self
            .catalog
            .set_operation_total(operation_id, discovered.candidates.len() as u64)?;
        let _ = app.emit("operation://progress", operation);

        let unchanged_started = Instant::now();
        let unchanged_candidates = discovered
            .candidates
            .iter()
            .filter_map(|candidate| candidate.as_ref().ok())
            .filter(|candidate| candidate.fingerprint_unchanged)
            .collect::<Vec<_>>();
        let fingerprint_unchanged_count = unchanged_candidates.len();
        let skipped_paths = self.catalog.mark_unchanged_ready_for_scan(
            source.id,
            scan_generation,
            &unchanged_candidates,
            media::EMBEDDING_STRATEGY_VERSION,
        )?;
        let terminal_failure_paths = self.catalog.terminal_failure_paths(source.id)?;
        let skipped_count = skipped_paths.len();
        if skipped_count > 0 {
            let current_path = discovered.candidates.iter().rev().find_map(|candidate| {
                candidate
                    .as_ref()
                    .ok()
                    .filter(|candidate| skipped_paths.contains(&candidate.relative_path))
                    .map(|candidate| candidate.relative_path.as_path())
            });
            let progress = self.catalog.advance_operation_by(
                operation_id,
                current_path,
                skipped_count as u64,
                0,
            )?;
            let _ = app.emit("operation://progress", progress);
        }
        tracing::info!(
            operation_id = %operation_id,
            fingerprint_unchanged_count,
            skipped_count,
            fallback_count = fingerprint_unchanged_count - skipped_count,
            elapsed_ms = unchanged_started.elapsed().as_millis(),
            "unchanged media reconciliation completed"
        );

        let mut candidates = discovered.candidates.into_iter().enumerate();
        let mut candidates_exhausted = false;
        let mut workers = JoinSet::new();
        let mut operation_canceled = false;
        let mut deferred_metadata = Vec::new();
        let preparation_workers = media_preparation_concurrency();
        tracing::info!(
            operation_id = %operation_id,
            preparation_workers,
            "media preparation concurrency configured"
        );
        let preparation = Arc::new(Semaphore::new(preparation_workers));

        while !candidates_exhausted || !workers.is_empty() {
            while !candidates_exhausted
                && !cancellation.is_cancelled()
                && workers.len() < MAX_CONCURRENT_INDEX_ITEMS
            {
                let Some((candidate_index, candidate)) = candidates.next() else {
                    candidates_exhausted = true;
                    break;
                };
                let candidate = match candidate {
                    Ok(candidate) => candidate,
                    Err(error) => {
                        tracing::warn!(error = %error, "skipped unreadable media candidate");
                        let progress = self.catalog.advance_operation(operation_id, None, true)?;
                        let _ = app.emit("operation://progress", progress);
                        continue;
                    }
                };
                if skipped_paths.contains(&candidate.relative_path) {
                    continue;
                }
                if !self
                    .catalog
                    .path_in_scope(source.id, &candidate.relative_path)?
                {
                    self.catalog.mark_excluded_seen(
                        source.id,
                        &candidate.relative_path,
                        scan_generation,
                    )?;
                    let progress = self.catalog.advance_operation(
                        operation_id,
                        Some(&candidate.relative_path),
                        false,
                    )?;
                    let _ = app.emit("operation://progress", progress);
                    continue;
                }
                let relative_path = candidate.relative_path.clone();
                let item = self.catalog.upsert_discovered_for_scan(
                    source.id,
                    &candidate,
                    Some(scan_generation),
                )?;
                if candidate.fingerprint_unchanged
                    && terminal_failure_paths.contains(&candidate.relative_path)
                {
                    tracing::debug!(
                        operation_id = %operation_id,
                        media_id = %item.id,
                        diagnostic = "terminal_failure_unchanged",
                        "unchanged terminal failure skipped"
                    );
                    let progress = self.catalog.advance_operation(
                        operation_id,
                        Some(&relative_path),
                        false,
                    )?;
                    let _ = app.emit("operation://progress", progress);
                    continue;
                }
                if item.index_status == IndexStatus::Ready {
                    tracing::debug!(
                        operation_id = %operation_id,
                        media_id = %item.id,
                        item_number = candidate_index + 1,
                        item_count = candidate_count,
                        "unchanged media item skipped"
                    );
                    let progress = self.catalog.advance_operation(
                        operation_id,
                        Some(&relative_path),
                        false,
                    )?;
                    let _ = app.emit("operation://progress", progress);
                    continue;
                }
                if candidate.file_size == 0 {
                    const EMPTY_FILE_MESSAGE: &str = "File is empty (0 bytes)";
                    self.catalog.record_index_failure(
                        source.id,
                        Some(item.id),
                        Some(&relative_path),
                        "local",
                        "unreadable_file",
                        "empty_file",
                        false,
                        EMPTY_FILE_MESSAGE,
                    )?;
                    self.catalog.set_status(
                        item.id,
                        IndexStatus::Failed,
                        Some(EMPTY_FILE_MESSAGE),
                    )?;
                    let _ = app.emit("catalog://asset-updated", item.id);
                    let progress =
                        self.catalog
                            .advance_operation(operation_id, Some(&relative_path), true)?;
                    let _ = app.emit("operation://progress", progress);
                    continue;
                }
                let absolute_path = source.root_path.join(&relative_path);
                let (has_content, has_metadata) = self.catalog.embedding_presence(item.row_id)?;
                let item_started = Instant::now();
                tracing::info!(
                    operation_id = %operation_id,
                    media_id = %item.id,
                    item_number = candidate_index + 1,
                    item_count = candidate_count,
                    media_type = item.media_type.as_str(),
                    source_format = %item.source_format,
                    file_size_bytes = item.file_size,
                    resume_content = has_content,
                    resume_metadata = has_metadata,
                    "media item indexing started"
                );
                let catalog = self.catalog.clone();
                let provider = provider.clone();
                let source = source.clone();
                let thumbnail_directory = self.thumbnail_directory.clone();
                let ffmpeg_path = self.ffmpeg_path.clone();
                let worker_cancellation = cancellation.clone();
                let defer_metadata = should_defer_metadata(candidate_count, candidate_index);
                let preparation = preparation.clone();
                workers.spawn(async move {
                    let result = if defer_metadata {
                        if item.index_status == IndexStatus::Partial && has_content && !has_metadata
                        {
                            prepare_item_metadata_batch(&catalog, &source, &item)
                        } else {
                            match process_item_content(
                                &catalog,
                                provider.as_ref(),
                                item.clone(),
                                absolute_path,
                                &thumbnail_directory,
                                ffmpeg_path.as_deref(),
                                &worker_cancellation,
                                preparation.as_ref(),
                            )
                            .await
                            {
                                Ok(analyzed) => {
                                    prepare_item_metadata_batch(&catalog, &source, &analyzed)
                                }
                                Err(error) => Err(error),
                            }
                        }
                    } else if item.index_status == IndexStatus::Partial
                        && has_content
                        && !has_metadata
                    {
                        embed_item_metadata(
                            &catalog,
                            provider.as_ref(),
                            &source,
                            &item,
                            &worker_cancellation,
                        )
                        .await
                        .map(|_| None)
                    } else {
                        process_item(
                            &catalog,
                            provider.as_ref(),
                            &source,
                            item.clone(),
                            absolute_path,
                            &thumbnail_directory,
                            ffmpeg_path.as_deref(),
                            &worker_cancellation,
                            preparation.as_ref(),
                        )
                        .await
                        .map(|_| None)
                    };
                    (item, relative_path, item_started, result)
                });
            }

            if cancellation.is_cancelled() {
                operation_canceled = true;
            }
            let Some(joined) = workers.join_next().await else {
                break;
            };
            let (item, relative_path, item_started, result) = joined
                .map_err(|error| RecallError::Internal(format!("index worker failed: {error}")))?;
            let failed = result.is_err();
            tracing::info!(
                operation_id = %operation_id,
                media_id = %item.id,
                elapsed_ms = item_started.elapsed().as_millis(),
                failed,
                "media item indexing finished"
            );
            if let Err(error) = result {
                if matches!(&error, RecallError::OperationCanceled) {
                    let (has_content, has_metadata) =
                        self.catalog.embedding_presence(item.row_id)?;
                    self.catalog.set_status(
                        item.id,
                        if has_content || has_metadata {
                            IndexStatus::Partial
                        } else {
                            IndexStatus::Pending
                        },
                        None,
                    )?;
                    operation_canceled = true;
                    continue;
                }
                tracing::warn!(media_id = %item.id, error = %error, "media indexing failed");
                let (category, diagnostic_code, retryable) = failure_classification(&error);
                self.catalog.record_index_failure(
                    source.id,
                    Some(item.id),
                    Some(&relative_path),
                    if matches!(
                        error,
                        RecallError::Embedding(_)
                            | RecallError::Authentication(_)
                            | RecallError::Quota(_)
                            | RecallError::Network(_)
                    ) {
                        "embedding"
                    } else {
                        "local"
                    },
                    category,
                    diagnostic_code,
                    retryable,
                    &error.public_message(),
                )?;
                let (has_content, has_metadata) = self.catalog.embedding_presence(item.row_id)?;
                let status = if has_content || has_metadata {
                    IndexStatus::Partial
                } else {
                    IndexStatus::Failed
                };
                self.catalog
                    .set_status(item.id, status, Some(&error.public_message()))?;
            } else if let Ok(Some(request)) = result {
                self.catalog
                    .resolve_failures_for_media(item.id, Some("local"), "file_changed")?;
                deferred_metadata.push(request);
                let _ = app.emit("catalog://asset-updated", item.id);
            } else {
                self.catalog
                    .resolve_failures_for_media(item.id, None, "indexed")?;
                let _ = app.emit("catalog://item-ready", item.id);
                let _ = app.emit("catalog://asset-updated", item.id);
            }
            let progress =
                self.catalog
                    .advance_operation(operation_id, Some(&relative_path), failed)?;
            let _ = app.emit("operation://progress", progress);
        }

        if cancellation.is_cancelled() || operation_canceled {
            let canceled =
                self.catalog
                    .finish_operation(operation_id, OperationStatus::Canceled, None)?;
            let _ = app.emit("operation://completed", canceled);
            return Ok(());
        }

        if !deferred_metadata.is_empty() {
            tracing::info!(
                operation_id = %operation_id,
                request_count = deferred_metadata.len(),
                "submitting deferred metadata embedding batches"
            );
            for requests in deferred_metadata.chunks(ASYNC_METADATA_BATCH_REQUESTS) {
                if requests.len() >= ASYNC_JSONL_MIN_REQUESTS {
                    self.batches
                        .submit_metadata_jsonl(
                            requests,
                            media::EMBEDDING_STRATEGY_VERSION,
                            self.catalog.embedding_dimensions(),
                        )
                        .await?;
                } else {
                    self.batches
                        .submit_metadata_inline(
                            requests,
                            media::EMBEDDING_STRATEGY_VERSION,
                            self.catalog.embedding_dimensions(),
                        )
                        .await?;
                }
            }
        }

        let missing =
            self.catalog
                .finish_source_scan(source.id, scan_generation, discovery_complete)?;
        let missing_count = missing.len();
        for id in missing {
            let _ = app.emit("catalog://asset-updated", id);
        }
        let _ = app.emit("catalog://source-reconciled", source.id);
        let completed =
            self.catalog
                .finish_operation(operation_id, OperationStatus::Completed, None)?;
        let _ = app.emit("operation://completed", completed);
        tracing::info!(
            operation_id = %operation_id,
            source_id = %source.id,
            elapsed_ms = scan_started.elapsed().as_millis(),
            candidate_count,
            missing_count,
            "source scan completed"
        );
        Ok(())
    }
}

struct DeferredEmbeddingProvider;

#[async_trait]
impl EmbeddingProvider for DeferredEmbeddingProvider {
    async fn embed_query(&self, _query: &str) -> Result<Embedding> {
        Err(missing_credentials())
    }

    async fn embed_metadata(&self, _title: &str, _document: &str) -> Result<Embedding> {
        Err(missing_credentials())
    }

    async fn embed_media(&self, _path: &Path, _mime_type: &str, _title: &str) -> Result<Embedding> {
        Err(missing_credentials())
    }
}

fn missing_credentials() -> RecallError {
    RecallError::Authentication(
        "Gemini credentials are not configured; embeddings remain pending".into(),
    )
}

fn failure_classification(error: &RecallError) -> (&'static str, &'static str, bool) {
    match error {
        RecallError::Authentication(_) => ("provider", "credentials_missing", false),
        RecallError::Quota(_) => ("provider", "quota_exceeded", true),
        RecallError::Embedding(_) => ("provider", "provider_error", true),
        RecallError::Network(_) => ("provider", "network_error", true),
        RecallError::UnsupportedMedia(message) if message.contains("FFmpeg") => {
            ("runtime", "runtime_unavailable", false)
        }
        RecallError::UnsupportedMedia(_) => ("unsupported_format", "unsupported_format", false),
        RecallError::Thumbnail(_) => ("unreadable_file", "decode_failed", false),
        RecallError::Metadata(_) => ("unreadable_file", "metadata_unreadable", true),
        RecallError::Filesystem(_) => ("filesystem", "filesystem_error", true),
        _ => ("runtime", "runtime_error", true),
    }
}

fn should_defer_metadata(candidate_count: usize, candidate_index: usize) -> bool {
    candidate_count >= ASYNC_BATCH_MIN_ASSETS && candidate_index >= ASYNC_BATCH_INTERACTIVE_PREFIX
}

#[allow(clippy::too_many_arguments)]
async fn process_item(
    catalog: &CatalogRepository,
    provider: &dyn EmbeddingProvider,
    source: &Source,
    item: MediaItem,
    absolute_path: PathBuf,
    thumbnail_directory: &Path,
    ffmpeg_path: Option<&Path>,
    cancellation: &CancellationToken,
    preparation: &Semaphore,
) -> Result<()> {
    let analyzed = process_item_content(
        catalog,
        provider,
        item,
        absolute_path,
        thumbnail_directory,
        ffmpeg_path,
        cancellation,
        preparation,
    )
    .await?;
    embed_item_metadata(catalog, provider, source, &analyzed, cancellation).await
}

#[allow(clippy::too_many_arguments)]
async fn process_item_content(
    catalog: &CatalogRepository,
    provider: &dyn EmbeddingProvider,
    item: MediaItem,
    absolute_path: PathBuf,
    thumbnail_directory: &Path,
    ffmpeg_path: Option<&Path>,
    cancellation: &CancellationToken,
    preparation: &Semaphore,
) -> Result<MediaItem> {
    if cancellation.is_cancelled() {
        return Err(RecallError::OperationCanceled);
    }
    let preparation_permit = tokio::select! {
        permit = preparation.acquire() => permit.map_err(|_| {
            RecallError::Internal("media preparation limiter closed".into())
        })?,
        () = cancellation.cancelled() => return Err(RecallError::OperationCanceled),
    };
    catalog.set_status(item.id, IndexStatus::Extracting, None)?;
    let analysis_started = Instant::now();
    let thumbnail_directory = thumbnail_directory.to_path_buf();
    let ffmpeg_path = ffmpeg_path.map(Path::to_path_buf);
    let analysis_cancellation = cancellation.clone();
    let media_type = item.media_type;
    let source_format = item.source_format.clone();
    let item_id = item.id;
    let analysis = tokio::task::spawn_blocking(move || {
        media::analyze(
            &absolute_path,
            media_type,
            &source_format,
            &thumbnail_directory,
            item_id,
            ffmpeg_path.as_deref(),
            &analysis_cancellation,
        )
    })
    .await
    .map_err(|error| RecallError::Internal(format!("media analysis task failed: {error}")))??;
    drop(preparation_permit);
    tracing::info!(
        media_id = %item.id,
        elapsed_ms = analysis_started.elapsed().as_millis(),
        visual_kind = analysis.visual_kind.as_str(),
        frame_count = ?analysis.frame_count,
        width = ?analysis.width,
        height = ?analysis.height,
        embedding_inputs = analysis.embedding_inputs.len(),
        embedding_transform = analysis.embedding_transform.as_str(),
        "media analysis completed"
    );
    if cancellation.is_cancelled() {
        cleanup_embedding_derivative(&analysis);
        return Err(RecallError::OperationCanceled);
    }
    if let Err(error) = catalog.update_analysis(
        item.id,
        CatalogAnalysis {
            captured_at: analysis.captured_at,
            width: analysis.width,
            height: analysis.height,
            duration_seconds: analysis.duration_seconds,
            camera: analysis.camera.as_deref(),
            latitude: analysis.latitude,
            longitude: analysis.longitude,
            thumbnail_path: analysis.thumbnail_path.as_deref(),
            preview_path: analysis.preview_path.as_deref(),
            visual_kind: analysis.visual_kind,
            frame_count: analysis.frame_count,
            embedding_mime_type: &analysis.embedding_mime_type,
            embedding_transform: analysis.embedding_transform,
            embedding_duration_seconds: analysis.embedding_duration_seconds,
            embedding_truncated: analysis.embedding_truncated,
            title: analysis.title.as_deref(),
            artist: analysis.artist.as_deref(),
            album: analysis.album.as_deref(),
            album_artist: analysis.album_artist.as_deref(),
            genre: analysis.genre.as_deref(),
            track_number: analysis.track_number,
            disc_number: analysis.disc_number,
            year: analysis.year,
            audio_codec: analysis.audio_codec.as_deref(),
            sample_rate: analysis.sample_rate,
            channel_count: analysis.channel_count,
            bit_rate: analysis.bit_rate,
        },
    ) {
        cleanup_embedding_derivative(&analysis);
        return Err(error);
    }

    for input in &analysis.embedding_inputs {
        let fingerprint = content_unit_fingerprint(&item.content_hash, input);
        let unit = EmbeddingUnitInput {
            kind: EmbeddingKind::Content,
            representation: input.representation,
            source_role: input.source_role,
            modality: input.modality,
            scope: input.scope,
            ordinal: input.ordinal,
            start_ms: input.start_ms,
            end_ms: input.end_ms,
            input_mime_type: &input.mime_type,
            input_hash: &fingerprint,
            transform: input.transform,
            strategy_version: media::EMBEDDING_STRATEGY_VERSION,
        };
        let (unit_row_id, ready) = catalog.ensure_embedding_unit(item.row_id, &unit)?;
        if ready {
            tracing::debug!(
                media_id = %item.id,
                embedding_unit_row_id = unit_row_id,
                representation = input.representation,
                "existing content embedding reused"
            );
            cleanup_embedding_input(input);
            continue;
        }
        let input_size_bytes = std::fs::metadata(&input.path)
            .map(|metadata| metadata.len())
            .unwrap_or_default();
        let embedding_started = Instant::now();
        tracing::info!(
            media_id = %item.id,
            embedding_unit_row_id = unit_row_id,
            representation = input.representation,
            modality = input.modality,
            input_mime_type = %input.mime_type,
            input_size_bytes,
            "content embedding request started"
        );
        let content_result = tokio::select! {
            result = provider.embed_media(
                &input.path,
                &input.mime_type,
                &item.filename,
            ) => result,
            () = cancellation.cancelled() => Err(RecallError::OperationCanceled),
        };
        tracing::info!(
            media_id = %item.id,
            embedding_unit_row_id = unit_row_id,
            elapsed_ms = embedding_started.elapsed().as_millis(),
            success = content_result.is_ok(),
            "content embedding request finished"
        );
        cleanup_embedding_input(input);
        let content = match content_result {
            Ok(content) => content,
            Err(error) => {
                if !matches!(error, RecallError::Authentication(_)) {
                    catalog.mark_embedding_unit_failed(unit_row_id, &error.public_message())?;
                }
                cleanup_embedding_derivative(&analysis);
                return Err(error);
            }
        };
        content.ensure_current(catalog.embedding_dimensions())?;
        let store_started = Instant::now();
        catalog.store_unit_embedding(
            unit_row_id,
            EmbeddingKind::Content,
            &fingerprint,
            &content.values,
        )?;
        tracing::debug!(
            media_id = %item.id,
            embedding_unit_row_id = unit_row_id,
            elapsed_ms = store_started.elapsed().as_millis(),
            dimensions = content.values.len(),
            "content embedding persisted"
        );
    }

    let mut analyzed_item = item.clone();
    analyzed_item.captured_at = Some(analysis.captured_at);
    analyzed_item.width = analysis.width;
    analyzed_item.height = analysis.height;
    analyzed_item.duration_seconds = analysis.duration_seconds;
    analyzed_item.visual_kind = analysis.visual_kind;
    analyzed_item.frame_count = analysis.frame_count;
    analyzed_item
        .preview_path
        .clone_from(&analysis.preview_path);
    analyzed_item.embedding_mime_type = Some(analysis.embedding_mime_type.clone());
    analyzed_item.embedding_transform = analysis.embedding_transform;
    analyzed_item.embedding_duration_seconds = analysis.embedding_duration_seconds;
    analyzed_item.embedding_truncated = analysis.embedding_truncated;
    analyzed_item.camera.clone_from(&analysis.camera);
    analyzed_item.latitude = analysis.latitude;
    analyzed_item.longitude = analysis.longitude;
    analyzed_item.title.clone_from(&analysis.title);
    analyzed_item.artist.clone_from(&analysis.artist);
    analyzed_item.album.clone_from(&analysis.album);
    analyzed_item
        .album_artist
        .clone_from(&analysis.album_artist);
    analyzed_item.genre.clone_from(&analysis.genre);
    analyzed_item.track_number = analysis.track_number;
    analyzed_item.disc_number = analysis.disc_number;
    analyzed_item.year = analysis.year;
    analyzed_item.audio_codec.clone_from(&analysis.audio_codec);
    analyzed_item.sample_rate = analysis.sample_rate;
    analyzed_item.channel_count = analysis.channel_count;
    analyzed_item.bit_rate = analysis.bit_rate;
    Ok(analyzed_item)
}

fn prepare_item_metadata_batch(
    catalog: &CatalogRepository,
    source: &Source,
    item: &MediaItem,
) -> Result<Option<AsyncMetadataEmbeddingInput>> {
    let document = metadata_document(item, source, item.width, item.height);
    let metadata_hash = blake3::hash(document.as_bytes()).to_hex().to_string();
    let metadata_unit = EmbeddingUnitInput {
        kind: EmbeddingKind::Metadata,
        representation: "file_metadata",
        source_role: "original",
        modality: "text",
        scope: "whole_file",
        ordinal: 0,
        start_ms: None,
        end_ms: None,
        input_mime_type: "text/plain",
        input_hash: &metadata_hash,
        transform: EmbeddingTransform::Original,
        strategy_version: media::EMBEDDING_STRATEGY_VERSION,
    };
    let (unit_row_id, ready) = catalog.ensure_embedding_unit(item.row_id, &metadata_unit)?;
    if ready {
        catalog.set_status(item.id, IndexStatus::Ready, None)?;
        return Ok(None);
    }
    catalog.set_status(item.id, IndexStatus::EmbeddingMetadata, None)?;
    Ok(Some(AsyncMetadataEmbeddingInput {
        embedding_unit_row_id: unit_row_id,
        key: format!("unit-{unit_row_id}"),
        kind: EmbeddingKind::Metadata,
        input_hash: metadata_hash,
        title: item.filename.clone(),
        document,
    }))
}

async fn embed_item_metadata(
    catalog: &CatalogRepository,
    provider: &dyn EmbeddingProvider,
    source: &Source,
    item: &MediaItem,
    cancellation: &CancellationToken,
) -> Result<()> {
    let document = metadata_document(item, source, item.width, item.height);
    let metadata_hash = blake3::hash(document.as_bytes()).to_hex().to_string();
    let metadata_unit = EmbeddingUnitInput {
        kind: EmbeddingKind::Metadata,
        representation: "file_metadata",
        source_role: "original",
        modality: "text",
        scope: "whole_file",
        ordinal: 0,
        start_ms: None,
        end_ms: None,
        input_mime_type: "text/plain",
        input_hash: &metadata_hash,
        transform: EmbeddingTransform::Original,
        strategy_version: media::EMBEDDING_STRATEGY_VERSION,
    };
    let (metadata_unit_row_id, has_metadata) =
        catalog.ensure_embedding_unit(item.row_id, &metadata_unit)?;
    if !has_metadata {
        catalog.set_status(item.id, IndexStatus::EmbeddingMetadata, None)?;
        let embedding_started = Instant::now();
        tracing::info!(
            media_id = %item.id,
            embedding_unit_row_id = metadata_unit_row_id,
            document_chars = document.chars().count(),
            "metadata embedding request started"
        );
        let metadata_result = tokio::select! {
            result = provider.embed_metadata(&item.filename, &document) => result,
            () = cancellation.cancelled() => Err(RecallError::OperationCanceled),
        };
        tracing::info!(
            media_id = %item.id,
            embedding_unit_row_id = metadata_unit_row_id,
            elapsed_ms = embedding_started.elapsed().as_millis(),
            success = metadata_result.is_ok(),
            "metadata embedding request finished"
        );
        let metadata = match metadata_result {
            Ok(metadata) => metadata,
            Err(error) => {
                if !matches!(error, RecallError::Authentication(_)) {
                    catalog.mark_embedding_unit_failed(
                        metadata_unit_row_id,
                        &error.public_message(),
                    )?;
                }
                return Err(error);
            }
        };
        metadata.ensure_current(catalog.embedding_dimensions())?;
        let store_started = Instant::now();
        catalog.store_unit_embedding(
            metadata_unit_row_id,
            EmbeddingKind::Metadata,
            &metadata_hash,
            &metadata.values,
        )?;
        tracing::debug!(
            media_id = %item.id,
            embedding_unit_row_id = metadata_unit_row_id,
            elapsed_ms = store_started.elapsed().as_millis(),
            dimensions = metadata.values.len(),
            "metadata embedding persisted"
        );
    } else {
        tracing::debug!(media_id = %item.id, "existing metadata embedding reused");
    }
    catalog.set_status(item.id, IndexStatus::Ready, None)?;
    Ok(())
}

fn cleanup_embedding_derivative(analysis: &media::MediaAnalysis) {
    for input in &analysis.embedding_inputs {
        cleanup_embedding_input(input);
    }
}

fn cleanup_embedding_input(input: &media::MediaEmbeddingInput) {
    if input.cleanup {
        if let Err(error) = std::fs::remove_file(&input.path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %error, "could not remove temporary embedding derivative");
            }
        }
    }
}

fn content_unit_fingerprint(content_hash: &str, input: &media::MediaEmbeddingInput) -> String {
    let value = format!(
        "{content_hash}|{}|{}|{}|{}|{:?}|{:?}|{}|{}",
        input.representation,
        input.source_role,
        input.modality,
        input.ordinal,
        input.start_ms,
        input.end_ms,
        input.mime_type,
        media::EMBEDDING_STRATEGY_VERSION
    );
    blake3::hash(value.as_bytes()).to_hex().to_string()
}

fn metadata_document(
    item: &MediaItem,
    source: &Source,
    width: Option<u32>,
    height: Option<u32>,
) -> String {
    let mut fields = vec![
        format!("media type {}", item.media_type.as_str()),
        format!("presentation {}", item.visual_kind.as_str()),
        format!("source format {}", item.source_format),
        format!("original MIME {}", item.mime_type),
    ];
    if !item.user_note.is_empty() {
        fields.insert(0, format!("User note: {}", item.user_note));
    }
    if let Some(frame_count) = item.frame_count {
        fields.push(format!("frame count {frame_count}"));
    }
    if item.embedding_transform != crate::domain::EmbeddingTransform::Unknown {
        fields.push(format!(
            "embedding transform {}",
            item.embedding_transform.as_str()
        ));
    }
    if item.embedding_truncated {
        fields.push("embedding uses a truncated derivative".into());
    }
    if let Some(captured_at) = item.captured_at {
        fields.push(format!("captured {}", captured_at.format("%Y-%m-%d %H:%M")));
        fields.push(captured_at.format("%B %Y").to_string());
    }
    if let Some(camera) = &item.camera {
        fields.push(format!("camera {camera}"));
    }
    if let (Some(width), Some(height)) = (width.or(item.width), height.or(item.height)) {
        fields.push(format!("dimensions {width} by {height}"));
    }
    if let Some(duration) = item.duration_seconds {
        fields.push(format!("duration {:.1} seconds", duration.max(0.0)));
    }
    if let Some(title) = &item.title {
        fields.push(format!("title {title}"));
    }
    if let Some(artist) = &item.artist {
        fields.push(format!("artist {artist}"));
    }
    if let Some(album) = &item.album {
        fields.push(format!("album {album}"));
    }
    if let Some(album_artist) = &item.album_artist {
        fields.push(format!("album artist {album_artist}"));
    }
    if let Some(genre) = &item.genre {
        fields.push(format!("genre {genre}"));
    }
    if let Some(track) = item.track_number {
        fields.push(format!("track {track}"));
    }
    if let Some(year) = item.year {
        fields.push(format!("year {year}"));
    }
    if let Some(codec) = &item.audio_codec {
        fields.push(format!("audio codec {codec}"));
    }
    fields.push(format!("source folder {}", source.name));
    if let Some(parent) = item
        .relative_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
    {
        fields.push(format!("folder {}", parent.to_string_lossy()));
    }
    fields.push(format!("filename {}", item.filename));
    if let (Some(latitude), Some(longitude)) = (item.latitude, item.longitude) {
        fields.push(format!("coordinates {latitude:.4}, {longitude:.4}"));
    }
    fields.join("; ")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use async_trait::async_trait;
    use chrono::Utc;

    use crate::{
        catalog::DiscoveredMedia,
        config::{DEFAULT_EMBEDDING_DIMENSIONS as EMBEDDING_DIMENSIONS, MODEL_ID, PROMPT_VERSION},
        database::Database,
        embed::Embedding,
    };

    struct FakeProvider {
        fail_first_metadata: bool,
        media_calls: AtomicUsize,
        metadata_calls: AtomicUsize,
    }

    impl FakeProvider {
        fn embedding() -> Embedding {
            Embedding {
                values: vec![0.0; EMBEDDING_DIMENSIONS],
                model: MODEL_ID.into(),
                dimensions: EMBEDDING_DIMENSIONS,
                prompt_version: PROMPT_VERSION,
            }
        }
    }

    #[async_trait]
    impl EmbeddingProvider for FakeProvider {
        async fn embed_query(&self, _query: &str) -> Result<Embedding> {
            Ok(Self::embedding())
        }

        async fn embed_metadata(&self, _title: &str, _document: &str) -> Result<Embedding> {
            let attempt = self.metadata_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail_first_metadata && attempt == 0 {
                return Err(RecallError::Embedding("fixture metadata failure".into()));
            }
            Ok(Self::embedding())
        }

        async fn embed_media(
            &self,
            _path: &Path,
            _mime_type: &str,
            _title: &str,
        ) -> Result<Embedding> {
            self.media_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Self::embedding())
        }
    }

    fn image_fixture() -> (
        tempfile::TempDir,
        CatalogRepository,
        Source,
        MediaItem,
        PathBuf,
        PathBuf,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("library");
        std::fs::create_dir(&root).unwrap();
        let media_path = root.join("photo.png");
        image::RgbImage::new(32, 24).save(&media_path).unwrap();
        let catalog = CatalogRepository::new(Arc::new(
            Database::open(directory.path().join("recall.sqlite3")).unwrap(),
        ));
        let source = catalog.add_source(&root).unwrap();
        let cancellation = CancellationToken::new();
        let candidate: DiscoveredMedia = media::discover(&source.root_path, &cancellation)
            .candidates
            .into_iter()
            .next()
            .expect("fixture candidate")
            .expect("readable fixture");
        let item = catalog.upsert_discovered(source.id, &candidate).unwrap();
        let thumbnails = directory.path().join("thumbnails");
        (directory, catalog, source, item, media_path, thumbnails)
    }

    #[test]
    fn metadata_serialization_has_stable_order() {
        let source = Source {
            id: Uuid::nil(),
            name: "Thailand Trip".into(),
            root_path: PathBuf::from("C:/photos"),
            created_at: Utc::now(),
            last_scanned_at: None,
            availability: crate::domain::SourceAvailability::Online,
            last_reconciled_at: None,
            last_monitor_error: None,
            watch_active: true,
            indexing_paused: false,
            indexing_priority: 0,
        };
        let item = MediaItem {
            row_id: 1,
            id: Uuid::nil(),
            source_id: source.id,
            relative_path: PathBuf::from("Bangkok/IMG_1.JPG"),
            filename: "IMG_1.JPG".into(),
            mime_type: "image/jpeg".into(),
            media_type: crate::domain::MediaType::Image,
            source_format: "jpeg".into(),
            visual_kind: crate::domain::VisualKind::Still,
            frame_count: Some(1),
            file_size: 10,
            modified_at: Utc::now(),
            content_hash: "hash".into(),
            captured_at: None,
            width: None,
            height: None,
            duration_seconds: None,
            camera: None,
            latitude: None,
            longitude: None,
            title: None,
            artist: None,
            album: None,
            album_artist: None,
            genre: None,
            track_number: None,
            disc_number: None,
            year: None,
            audio_codec: None,
            sample_rate: None,
            channel_count: None,
            bit_rate: None,
            thumbnail_path: None,
            preview_path: None,
            embedding_mime_type: Some("image/jpeg".into()),
            embedding_transform: crate::domain::EmbeddingTransform::Original,
            embedding_duration_seconds: None,
            embedding_truncated: false,
            index_status: IndexStatus::Pending,
            index_error: None,
            availability: crate::domain::MediaAvailability::Available,
            missing_since: None,
            content_revision: 1,
            in_scope: true,
            user_note: String::new(),
            note_revision: 0,
            note_updated_at: None,
            note_embedding_state: crate::domain::NoteEmbeddingState::Current,
        };
        assert_eq!(
            metadata_document(&item, &source, Some(4000), Some(3000)),
            "media type image; presentation still; source format jpeg; original MIME image/jpeg; frame count 1; embedding transform original; dimensions 4000 by 3000; source folder Thailand Trip; folder Bangkok; filename IMG_1.JPG"
        );
    }

    #[test]
    fn large_scans_keep_an_interactive_prefix_then_defer_metadata() {
        assert!(!should_defer_metadata(ASYNC_BATCH_MIN_ASSETS - 1, 10_000));
        assert!(!should_defer_metadata(
            ASYNC_BATCH_MIN_ASSETS,
            ASYNC_BATCH_INTERACTIVE_PREFIX - 1
        ));
        assert!(should_defer_metadata(
            ASYNC_BATCH_MIN_ASSETS,
            ASYNC_BATCH_INTERACTIVE_PREFIX
        ));
    }

    #[tokio::test]
    async fn partial_failure_resumes_without_reembedding_content() {
        let (_directory, catalog, source, item, media_path, thumbnails) = image_fixture();
        let provider = FakeProvider {
            fail_first_metadata: true,
            media_calls: AtomicUsize::new(0),
            metadata_calls: AtomicUsize::new(0),
        };
        let cancellation = CancellationToken::new();

        let first = process_item(
            &catalog,
            &provider,
            &source,
            item.clone(),
            media_path.clone(),
            &thumbnails,
            None,
            &cancellation,
            &Semaphore::new(1),
        )
        .await;
        assert!(matches!(first, Err(RecallError::Embedding(_))));
        assert_eq!(
            catalog.embedding_presence(item.row_id).unwrap(),
            (true, false)
        );
        catalog
            .set_status(item.id, IndexStatus::Partial, Some("fixture failure"))
            .unwrap();

        process_item(
            &catalog,
            &provider,
            &source,
            item.clone(),
            media_path,
            &thumbnails,
            None,
            &cancellation,
            &Semaphore::new(1),
        )
        .await
        .unwrap();

        assert_eq!(
            catalog.embedding_presence(item.row_id).unwrap(),
            (true, true)
        );
        assert_eq!(
            catalog.get_media(item.id).unwrap().index_status,
            IndexStatus::Ready
        );
        assert_eq!(provider.media_calls.load(Ordering::SeqCst), 1);
        assert_eq!(provider.metadata_calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn pre_canceled_item_does_not_start_analysis_or_embedding() {
        let (_directory, catalog, source, item, media_path, thumbnails) = image_fixture();
        let provider = FakeProvider {
            fail_first_metadata: false,
            media_calls: AtomicUsize::new(0),
            metadata_calls: AtomicUsize::new(0),
        };
        let cancellation = CancellationToken::new();
        cancellation.cancel();

        let result = process_item(
            &catalog,
            &provider,
            &source,
            item.clone(),
            media_path,
            &thumbnails,
            None,
            &cancellation,
            &Semaphore::new(1),
        )
        .await;

        assert!(matches!(result, Err(RecallError::OperationCanceled)));
        assert_eq!(
            catalog.embedding_presence(item.row_id).unwrap(),
            (false, false)
        );
        assert_eq!(provider.media_calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            catalog.get_media(item.id).unwrap().index_status,
            IndexStatus::Pending
        );
    }

    #[test]
    fn decode_failures_are_terminal_unreadable_issues() {
        assert_eq!(
            failure_classification(&RecallError::Thumbnail("unexpected end of file".into())),
            ("unreadable_file", "decode_failed", false)
        );
        assert_eq!(
            failure_classification(&RecallError::Filesystem(std::io::Error::other("offline",))),
            ("filesystem", "filesystem_error", true)
        );
    }
}
