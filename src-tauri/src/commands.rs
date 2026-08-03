use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

use crate::{
    domain::{
        AssetSummary, CatalogAsset, FolderGroup, FolderReference, IndexFailure,
        MediaIndexingDetail, MediaItem, MediaSummary, MediaType, Operation, Page, QueueSnapshot,
        RulePreview, Source, SourceIndexRule, SourceRuleAction,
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
    pub group_id: Option<Uuid>,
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
    pub group_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchRulesInput {
    pub rules: Vec<SourceRuleInput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRuleInput {
    pub relative_folder: PathBuf,
    pub action: SourceRuleAction,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupFoldersInput {
    pub folders: Vec<FolderReference>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveNoteInput {
    pub note: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailureFilters {
    pub source_id: Option<Uuid>,
    pub group_id: Option<Uuid>,
    pub category: Option<String>,
    pub stage: Option<String>,
    pub include_resolved: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryFailuresInput {
    pub failure_ids: Vec<Uuid>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelocationPreview {
    pub source_id: Uuid,
    pub new_root: String,
    pub exact_matches: u64,
    pub conflicts: Vec<String>,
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
pub async fn choose_source_subfolder(
    app: AppHandle,
    state: State<'_, AppState>,
    source_id: Uuid,
) -> Result<Option<String>> {
    let source = state.catalog.get_source(source_id)?;
    let Some(selected) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    let selected = selected.into_path().map_err(|error| {
        RecallError::InvalidInput(format!("selected folder is not local: {error}"))
    })?;
    let selected = selected.canonicalize()?;
    let root = source.root_path.canonicalize()?;
    let relative = selected.strip_prefix(&root).map_err(|_| {
        RecallError::InvalidInput("The selected folder must be inside the source".into())
    })?;
    Ok(Some(relative.to_string_lossy().into_owned()))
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
    state.catalog.list_media_scoped(
        input.source_id,
        input.group_id,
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
            group_id: input.group_id,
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

#[tauri::command]
pub fn list_folder_groups(state: State<'_, AppState>) -> Result<Vec<FolderGroup>> {
    state.catalog.list_folder_groups()
}

#[tauri::command]
pub fn create_folder_group(state: State<'_, AppState>, name: String) -> Result<FolderGroup> {
    state.catalog.create_folder_group(&name)
}

#[tauri::command]
pub fn rename_folder_group(
    state: State<'_, AppState>,
    group_id: Uuid,
    name: String,
) -> Result<FolderGroup> {
    state.catalog.rename_folder_group(group_id, &name)
}

#[tauri::command]
pub fn replace_folder_group_folders(
    state: State<'_, AppState>,
    group_id: Uuid,
    input: GroupFoldersInput,
) -> Result<FolderGroup> {
    state
        .catalog
        .replace_folder_group_folders(group_id, &input.folders)
}

#[tauri::command]
pub fn delete_folder_group(state: State<'_, AppState>, group_id: Uuid) -> Result<()> {
    state.catalog.delete_folder_group(group_id)
}

#[tauri::command]
pub fn list_source_index_rules(
    state: State<'_, AppState>,
    source_id: Uuid,
) -> Result<Vec<SourceIndexRule>> {
    state.catalog.list_source_rules(source_id)
}

fn source_rule_pairs(input: SearchRulesInput) -> Vec<(PathBuf, SourceRuleAction)> {
    input
        .rules
        .into_iter()
        .map(|rule| (rule.relative_folder, rule.action))
        .collect()
}

#[tauri::command]
pub fn preview_source_index_rules(
    state: State<'_, AppState>,
    source_id: Uuid,
    input: SearchRulesInput,
) -> Result<RulePreview> {
    state
        .catalog
        .preview_source_rules(source_id, &source_rule_pairs(input))
}

#[tauri::command]
pub async fn apply_source_index_rules(
    app: AppHandle,
    state: State<'_, AppState>,
    source_id: Uuid,
    input: SearchRulesInput,
) -> Result<Vec<SourceIndexRule>> {
    let applied = state
        .catalog
        .apply_source_rules(source_id, &source_rule_pairs(input))?;
    let _ = state.indexer.start(app, source_id).await;
    Ok(applied)
}

#[tauri::command]
pub fn get_index_queue_snapshot(state: State<'_, AppState>) -> Result<QueueSnapshot> {
    state.catalog.queue_snapshot()
}

#[tauri::command]
pub fn set_index_lane_paused(
    state: State<'_, AppState>,
    lane: String,
    paused: bool,
) -> Result<QueueSnapshot> {
    state.catalog.set_lane_paused(&lane, paused)
}

#[tauri::command]
pub fn set_source_indexing_paused(
    state: State<'_, AppState>,
    source_id: Uuid,
    paused: bool,
) -> Result<Source> {
    state.catalog.set_source_paused(source_id, paused)
}

#[tauri::command]
pub fn reprioritize_source(
    state: State<'_, AppState>,
    source_id: Uuid,
    priority: i32,
) -> Result<Source> {
    state.catalog.reprioritize_source(source_id, priority)
}

#[tauri::command]
pub fn list_index_failures(
    state: State<'_, AppState>,
    input: FailureFilters,
) -> Result<Vec<IndexFailure>> {
    state.catalog.list_index_failures(
        input.source_id,
        input.group_id,
        input.category.as_deref(),
        input.stage.as_deref(),
        input.include_resolved.unwrap_or(false),
    )
}

#[tauri::command]
pub async fn retry_index_failures(
    app: AppHandle,
    state: State<'_, AppState>,
    input: RetryFailuresInput,
) -> Result<Vec<Operation>> {
    let source_ids = state.catalog.request_failure_retries(&input.failure_ids)?;
    let mut operations = Vec::with_capacity(source_ids.len());
    for source_id in source_ids {
        operations.push(state.indexer.start(app.clone(), source_id).await?);
    }
    Ok(operations)
}

#[tauri::command]
pub async fn save_media_note(
    app: AppHandle,
    state: State<'_, AppState>,
    media_id: Uuid,
    input: SaveNoteInput,
) -> Result<MediaItem> {
    let item = state.catalog.save_media_note(media_id, &input.note)?;
    let indexer = state.indexer.clone();
    let source_id = item.source_id;
    tauri::async_runtime::spawn(async move {
        let _ = indexer.start(app, source_id).await;
    });
    Ok(item)
}

#[tauri::command]
pub fn preview_source_relocation(
    state: State<'_, AppState>,
    source_id: Uuid,
    new_root: String,
) -> Result<RelocationPreview> {
    let root = PathBuf::from(new_root).canonicalize()?;
    if !root.is_dir() {
        return Err(RecallError::InvalidInput(
            "The selected source must be an existing directory".into(),
        ));
    }
    let source = state.catalog.get_source(source_id)?;
    let media = state
        .catalog
        .list_media(Some(source.id), None, 0, 100_000)?;
    let exact_matches = media
        .items
        .iter()
        .filter(|item| root.join(&item.relative_path).is_file())
        .count() as u64;
    Ok(RelocationPreview {
        source_id,
        new_root: root.to_string_lossy().into_owned(),
        exact_matches,
        conflicts: Vec::new(),
    })
}

#[tauri::command]
pub async fn confirm_source_relocation(
    app: AppHandle,
    state: State<'_, AppState>,
    source_id: Uuid,
    new_root: String,
) -> Result<Source> {
    let old = state.catalog.get_source(source_id)?;
    state.monitor.unwatch_source(source_id, &old.root_path);
    let source = state
        .catalog
        .relocate_source(source_id, &PathBuf::from(new_root))?;
    app.asset_protocol_scope()
        .allow_directory(&source.root_path, true)
        .map_err(|error| {
            RecallError::Internal(format!("could not authorize source media: {error}"))
        })?;
    state.monitor.watch_source(&source)?;
    let _ = state.indexer.start(app, source.id).await;
    Ok(source)
}
