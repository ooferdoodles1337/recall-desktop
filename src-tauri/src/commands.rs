use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

use crate::{
    domain::{
        AssetSummary, CatalogAsset, MediaIndexingDetail, MediaItem, MediaSummary, MediaType,
        Operation, Page, Source,
    },
    embed::{batch::EmbeddingBatchJob, EmbeddingProvider},
    error::{RecallError, Result},
    search::{AssetSearchResponse, SearchInput, SearchResponse},
    state::AppState,
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub source_count: u64,
    pub media_count: u64,
    pub credential_status: CredentialStatus,
    pub embedding_dimensions: usize,
    pub embedding_dimension_options: &'static [usize],
    pub model: &'static str,
    pub supported_asset_types: &'static [&'static str],
    pub supported_audio_formats: &'static [&'static str],
    pub media_runtime: crate::media::MediaRuntimeInfo,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CredentialStatus {
    Missing,
    Configured,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListMediaInput {
    pub source_id: Option<Uuid>,
    pub media_type: Option<MediaType>,
    pub offset: Option<u32>,
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListAssetsInput {
    pub source_id: Option<Uuid>,
    pub asset_type: Option<MediaType>,
    pub offset: Option<u32>,
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSearchInput {
    pub query: String,
    pub asset_type: Option<MediaType>,
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiSettingsInput {
    pub api_key: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingDimensionsInput {
    pub dimensions: usize,
}

#[tauri::command]
pub async fn get_app_status(state: State<'_, AppState>) -> Result<AppStatus> {
    let (source_count, media_count) = state.catalog.counts()?;
    Ok(AppStatus {
        source_count,
        media_count,
        credential_status: if state.credentials.configured().await {
            CredentialStatus::Configured
        } else {
            CredentialStatus::Missing
        },
        embedding_dimensions: state.catalog.embedding_dimensions(),
        embedding_dimension_options: &crate::config::EMBEDDING_DIMENSION_OPTIONS,
        model: crate::config::MODEL_ID,
        supported_asset_types: &["image", "video", "audio"],
        supported_audio_formats: &[
            "mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "aiff", "alac", "wma", "amr",
        ],
        media_runtime: state.media_runtime.clone(),
    })
}

#[tauri::command]
pub fn set_embedding_dimensions(
    state: State<'_, AppState>,
    input: EmbeddingDimensionsInput,
) -> Result<crate::database::DimensionChange> {
    state.catalog.set_embedding_dimensions(input.dimensions)
}

#[tauri::command]
pub async fn save_gemini_settings(
    state: State<'_, AppState>,
    input: GeminiSettingsInput,
) -> Result<CredentialStatus> {
    let started = Instant::now();
    tracing::info!("Gemini credential validation started");
    let validation_started = Instant::now();
    let validation = state.credentials.validate(&input.api_key).await;
    tracing::info!(
        elapsed_ms = validation_started.elapsed().as_millis(),
        success = validation.is_ok(),
        "Gemini credential validation finished"
    );
    validation?;
    state.credentials.save(input.api_key).await?;
    tracing::info!(
        elapsed_ms = started.elapsed().as_millis(),
        "Gemini credential saved"
    );
    Ok(CredentialStatus::Configured)
}

#[tauri::command]
pub async fn test_gemini_connection(state: State<'_, AppState>) -> Result<CredentialStatus> {
    let started = Instant::now();
    tracing::info!("Gemini connection test started");
    let provider = state.credentials.provider().await?;
    let result = provider.embed_query("Recall connection test").await;
    tracing::info!(
        elapsed_ms = started.elapsed().as_millis(),
        success = result.is_ok(),
        "Gemini connection test finished"
    );
    result?;
    Ok(CredentialStatus::Configured)
}

#[tauri::command]
pub async fn remove_gemini_settings(state: State<'_, AppState>) -> Result<CredentialStatus> {
    state.credentials.remove().await?;
    tracing::info!("Gemini credential removed");
    Ok(if state.credentials.configured().await {
        CredentialStatus::Configured
    } else {
        CredentialStatus::Missing
    })
}

#[tauri::command]
pub async fn choose_source_folder(app: AppHandle) -> Result<Option<String>> {
    let selected = app.dialog().file().blocking_pick_folder();
    selected
        .map(|path| {
            path.into_path()
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(|error| {
                    RecallError::InvalidInput(format!("selected folder is not local: {error}"))
                })
        })
        .transpose()
}

#[tauri::command]
pub fn add_source(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<Source> {
    let started = Instant::now();
    let source = state.catalog.add_source(&PathBuf::from(path))?;
    app.asset_protocol_scope()
        .allow_directory(&source.root_path, true)
        .map_err(|error| {
            RecallError::Internal(format!("could not authorize source media: {error}"))
        })?;
    if let Err(error) = state.monitor.watch_source(&source) {
        tracing::warn!(source_id = %source.id, error = %error,
            "source will use periodic reconciliation because live monitoring is unavailable");
        state.catalog.record_source_monitor_error(
            source.id,
            "Live monitoring is unavailable; Recall will reconcile this source periodically",
            !source.root_path.is_dir(),
        )?;
    }
    tracing::info!(
        source_id = %source.id,
        elapsed_ms = started.elapsed().as_millis(),
        "source added"
    );
    Ok(source)
}

#[tauri::command]
pub fn list_sources(state: State<'_, AppState>) -> Result<Vec<Source>> {
    state.catalog.list_sources()
}

#[tauri::command]
pub fn remove_source(app: AppHandle, state: State<'_, AppState>, source_id: Uuid) -> Result<()> {
    let started = Instant::now();
    let source = state.catalog.get_source(source_id)?;
    state.monitor.unwatch_source(source_id, &source.root_path);
    state.catalog.remove_source(source_id)?;
    app.asset_protocol_scope()
        .forbid_directory(&source.root_path, true)
        .map_err(|error| {
            RecallError::Internal(format!("could not revoke source media: {error}"))
        })?;
    tracing::info!(
        source_id = %source_id,
        elapsed_ms = started.elapsed().as_millis(),
        "source removed"
    );
    Ok(())
}

#[tauri::command]
pub async fn scan_source(
    app: AppHandle,
    state: State<'_, AppState>,
    source_id: Uuid,
) -> Result<Operation> {
    tracing::info!(source_id = %source_id, "source scan requested");
    state.indexer.start(app, source_id).await
}

#[tauri::command]
pub fn cancel_operation(state: State<'_, AppState>, operation_id: Uuid) -> Result<()> {
    tracing::info!(operation_id = %operation_id, "index operation cancellation requested");
    state.indexer.cancel(operation_id)
}

#[tauri::command]
pub fn get_operation(state: State<'_, AppState>, operation_id: Uuid) -> Result<Operation> {
    state.catalog.get_operation(operation_id)
}

#[tauri::command]
pub fn list_recent_operations(state: State<'_, AppState>) -> Result<Vec<Operation>> {
    state.catalog.list_recent_operations()
}

#[tauri::command]
pub async fn retry_failed_items(
    app: AppHandle,
    state: State<'_, AppState>,
    operation_id: Uuid,
) -> Result<Operation> {
    let operation = state.catalog.get_operation(operation_id)?;
    let source_id = operation
        .source_id
        .ok_or_else(|| RecallError::InvalidInput("Operation has no source to retry".into()))?;
    state.indexer.start(app, source_id).await
}

#[tauri::command]
pub fn list_media(state: State<'_, AppState>, input: ListMediaInput) -> Result<Page<MediaSummary>> {
    state.catalog.list_media(
        input.source_id,
        input.media_type,
        input.offset.unwrap_or(0),
        input.limit.unwrap_or(100).clamp(1, 500),
    )
}

#[tauri::command]
pub fn list_missing_media(
    state: State<'_, AppState>,
    input: ListMediaInput,
) -> Result<Page<MediaSummary>> {
    state.catalog.list_missing_media(
        input.source_id,
        input.media_type,
        input.offset.unwrap_or(0),
        input.limit.unwrap_or(100).clamp(1, 500),
    )
}

#[tauri::command]
pub fn get_media(state: State<'_, AppState>, media_id: Uuid) -> Result<MediaItem> {
    state.catalog.get_media(media_id)
}

#[tauri::command]
pub fn list_assets(
    state: State<'_, AppState>,
    input: ListAssetsInput,
) -> Result<Page<AssetSummary>> {
    state.catalog.list_media(
        input.source_id,
        input.asset_type,
        input.offset.unwrap_or(0),
        input.limit.unwrap_or(100).clamp(1, 500),
    )
}

#[tauri::command]
pub fn get_asset(state: State<'_, AppState>, asset_id: Uuid) -> Result<CatalogAsset> {
    state.catalog.get_media(asset_id)
}

#[tauri::command]
pub fn get_asset_indexing(
    state: State<'_, AppState>,
    asset_id: Uuid,
) -> Result<MediaIndexingDetail> {
    state.catalog.get_media_indexing(asset_id)
}

#[tauri::command]
pub fn list_embedding_batches(state: State<'_, AppState>) -> Result<Vec<EmbeddingBatchJob>> {
    state.batches.list_jobs()
}

#[tauri::command]
pub fn get_api_usage(state: State<'_, AppState>) -> Result<crate::catalog::ApiUsageSummary> {
    state.catalog.api_usage_summary()
}

#[tauri::command]
pub fn get_asset_display_path(state: State<'_, AppState>, asset_id: Uuid) -> Result<String> {
    Ok(state
        .catalog
        .display_media_path(asset_id)?
        .to_string_lossy()
        .into_owned())
}

#[tauri::command]
pub fn open_asset(app: AppHandle, state: State<'_, AppState>, asset_id: Uuid) -> Result<()> {
    let path = state.catalog.absolute_media_path(asset_id)?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|error| RecallError::Filesystem(std::io::Error::other(error)))
}

#[tauri::command]
pub fn reveal_asset(app: AppHandle, state: State<'_, AppState>, asset_id: Uuid) -> Result<()> {
    let path = state.catalog.absolute_media_path(asset_id)?;
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|error| RecallError::Filesystem(std::io::Error::other(error)))
}

#[tauri::command]
pub async fn reindex_asset(
    app: AppHandle,
    state: State<'_, AppState>,
    asset_id: Uuid,
) -> Result<Operation> {
    tracing::info!(media_id = %asset_id, "single asset reindex requested");
    let source_id = state.catalog.invalidate_media(asset_id)?;
    state.indexer.start(app, source_id).await
}

#[tauri::command]
pub fn get_media_asset_path(state: State<'_, AppState>, media_id: Uuid) -> Result<String> {
    Ok(state
        .catalog
        .display_media_path(media_id)?
        .to_string_lossy()
        .into_owned())
}

#[tauri::command]
pub async fn search_media(
    state: State<'_, AppState>,
    input: SearchInput,
) -> Result<SearchResponse> {
    state.search.search(input).await
}

#[tauri::command]
pub async fn search_assets(
    state: State<'_, AppState>,
    input: AssetSearchInput,
) -> Result<AssetSearchResponse> {
    state
        .search
        .search(SearchInput {
            query: input.query,
            media_type: input.asset_type,
            limit: input.limit,
        })
        .await
        .map(Into::into)
}

#[tauri::command]
pub fn open_original(app: AppHandle, state: State<'_, AppState>, media_id: Uuid) -> Result<()> {
    let path = state.catalog.absolute_media_path(media_id)?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|error| RecallError::Filesystem(std::io::Error::other(error)))
}

#[tauri::command]
pub fn reveal_original(app: AppHandle, state: State<'_, AppState>, media_id: Uuid) -> Result<()> {
    let path = state.catalog.absolute_media_path(media_id)?;
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|error| RecallError::Filesystem(std::io::Error::other(error)))
}

#[tauri::command]
pub fn copy_original_file(state: State<'_, AppState>, media_id: Uuid) -> Result<String> {
    let path = state.catalog.absolute_media_path(media_id)?;
    if !path.is_file() {
        return Err(RecallError::InvalidInput(
            "Original file is unavailable".into(),
        ));
    }
    crate::clipboard::copy_file(&path)?;
    Ok(path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into()))
}

#[tauri::command]
pub fn copy_original_path(state: State<'_, AppState>, media_id: Uuid) -> Result<()> {
    let path = state.catalog.absolute_media_path(media_id)?;
    if !path.is_file() {
        return Err(RecallError::InvalidInput(
            "Original file is unavailable".into(),
        ));
    }
    crate::clipboard::copy_text(&path.to_string_lossy())
}
