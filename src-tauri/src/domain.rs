use chrono::{DateTime, FixedOffset, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: Uuid,
    pub name: String,
    pub root_path: PathBuf,
    pub created_at: DateTime<Utc>,
    pub last_scanned_at: Option<DateTime<Utc>>,
    pub availability: SourceAvailability,
    pub last_reconciled_at: Option<DateTime<Utc>>,
    pub last_monitor_error: Option<String>,
    pub watch_active: bool,
    pub indexing_paused: bool,
    pub indexing_priority: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceAvailability {
    Online,
    Offline,
    Degraded,
}

impl TryFrom<&str> for SourceAvailability {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "online" => Ok(Self::Online),
            "offline" => Ok(Self::Offline),
            "degraded" => Ok(Self::Degraded),
            _ => Err(format!("unknown source availability: {value}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaAvailability {
    Available,
    Missing,
    Unreadable,
    Unsupported,
}

impl TryFrom<&str> for MediaAvailability {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "available" => Ok(Self::Available),
            "missing" => Ok(Self::Missing),
            "unreadable" => Ok(Self::Unreadable),
            "unsupported" => Ok(Self::Unsupported),
            _ => Err(format!("unknown media availability: {value}")),
        }
    }
}

impl MediaAvailability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Missing => "missing",
            Self::Unreadable => "unreadable",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    Image,
    Video,
    Audio,
}

impl MediaType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
        }
    }
}

impl TryFrom<&str> for MediaType {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "image" => Ok(Self::Image),
            "video" => Ok(Self::Video),
            "audio" => Ok(Self::Audio),
            _ => Err(format!("unknown media type: {value}")),
        }
    }
}

/// How the original asset should be presented to the user. This deliberately
/// describes the source file, not a derivative created for Gemini.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualKind {
    Unknown,
    Still,
    Animation,
    Video,
    Audio,
}

impl VisualKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Still => "still",
            Self::Animation => "animation",
            Self::Video => "video",
            Self::Audio => "audio",
        }
    }
}

impl TryFrom<&str> for VisualKind {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "unknown" => Ok(Self::Unknown),
            "still" => Ok(Self::Still),
            "animation" => Ok(Self::Animation),
            "video" => Ok(Self::Video),
            "audio" => Ok(Self::Audio),
            _ => Err(format!("unknown visual kind: {value}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingTransform {
    Unknown,
    Original,
    StillImageTranscode,
    AnimationTranscode,
    VideoTranscode,
    VideoClip,
    AudioTranscode,
    AudioClip,
}

impl EmbeddingTransform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Original => "original",
            Self::StillImageTranscode => "still_image_transcode",
            Self::AnimationTranscode => "animation_transcode",
            Self::VideoTranscode => "video_transcode",
            Self::VideoClip => "video_clip",
            Self::AudioTranscode => "audio_transcode",
            Self::AudioClip => "audio_clip",
        }
    }
}

impl TryFrom<&str> for EmbeddingTransform {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "unknown" => Ok(Self::Unknown),
            "original" => Ok(Self::Original),
            "still_image_transcode" => Ok(Self::StillImageTranscode),
            "animation_transcode" => Ok(Self::AnimationTranscode),
            "video_transcode" => Ok(Self::VideoTranscode),
            "video_clip" => Ok(Self::VideoClip),
            "audio_transcode" => Ok(Self::AudioTranscode),
            "audio_clip" => Ok(Self::AudioClip),
            _ => Err(format!("unknown embedding transform: {value}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexStatus {
    Pending,
    Extracting,
    EmbeddingContent,
    EmbeddingMetadata,
    Ready,
    Partial,
    Failed,
}

impl IndexStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Extracting => "extracting",
            Self::EmbeddingContent => "embedding_content",
            Self::EmbeddingMetadata => "embedding_metadata",
            Self::Ready => "ready",
            Self::Partial => "partial",
            Self::Failed => "failed",
        }
    }
}

impl TryFrom<&str> for IndexStatus {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "pending" => Ok(Self::Pending),
            "extracting" => Ok(Self::Extracting),
            "embedding_content" => Ok(Self::EmbeddingContent),
            "embedding_metadata" => Ok(Self::EmbeddingMetadata),
            "ready" => Ok(Self::Ready),
            "partial" => Ok(Self::Partial),
            "failed" => Ok(Self::Failed),
            _ => Err(format!("unknown index status: {value}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EmbeddingKind {
    Content,
    Metadata,
}

impl EmbeddingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::Metadata => "metadata",
        }
    }
}

impl TryFrom<&str> for EmbeddingKind {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "content" => Ok(Self::Content),
            "metadata" => Ok(Self::Metadata),
            _ => Err(format!("unknown embedding kind: {value}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    #[serde(skip)]
    pub row_id: i64,
    pub id: Uuid,
    pub source_id: Uuid,
    pub relative_path: PathBuf,
    pub filename: String,
    pub mime_type: String,
    pub media_type: MediaType,
    pub source_format: String,
    pub visual_kind: VisualKind,
    pub frame_count: Option<u32>,
    pub file_size: u64,
    pub modified_at: DateTime<Utc>,
    pub content_hash: String,
    pub captured_at: Option<DateTime<FixedOffset>>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_seconds: Option<f64>,
    pub camera: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    pub audio_codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channel_count: Option<u32>,
    pub bit_rate: Option<u64>,
    #[serde(rename = "thumbnailUrl")]
    pub thumbnail_path: Option<PathBuf>,
    #[serde(rename = "previewUrl")]
    pub preview_path: Option<PathBuf>,
    pub embedding_mime_type: Option<String>,
    pub embedding_transform: EmbeddingTransform,
    pub embedding_duration_seconds: Option<f64>,
    pub embedding_truncated: bool,
    pub index_status: IndexStatus,
    pub index_error: Option<String>,
    pub availability: MediaAvailability,
    pub missing_since: Option<DateTime<Utc>>,
    pub content_revision: u64,
    pub in_scope: bool,
    pub user_note: String,
    pub note_revision: u64,
    pub note_updated_at: Option<DateTime<Utc>>,
    pub note_embedding_state: NoteEmbeddingState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSummary {
    pub id: Uuid,
    pub source_id: Uuid,
    pub filename: String,
    pub relative_path: PathBuf,
    pub mime_type: String,
    pub media_type: MediaType,
    pub source_format: String,
    pub visual_kind: VisualKind,
    pub frame_count: Option<u32>,
    pub captured_at: Option<DateTime<FixedOffset>>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_seconds: Option<f64>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub thumbnail_url: Option<String>,
    pub preview_url: Option<String>,
    pub embedding_mime_type: Option<String>,
    pub embedding_transform: EmbeddingTransform,
    pub embedding_duration_seconds: Option<f64>,
    pub embedding_truncated: bool,
    pub index_status: IndexStatus,
    pub index_error: Option<String>,
    pub availability: MediaAvailability,
    pub missing_since: Option<DateTime<Utc>>,
    pub in_scope: bool,
    pub user_note: String,
    pub note_embedding_state: NoteEmbeddingState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteEmbeddingState {
    Current,
    Pending,
    Embedding,
    Failed,
}

impl TryFrom<&str> for NoteEmbeddingState {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "current" => Ok(Self::Current),
            "pending" => Ok(Self::Pending),
            "embedding" => Ok(Self::Embedding),
            "failed" => Ok(Self::Failed),
            _ => Err(format!("unknown note embedding state: {value}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderReference {
    pub source_id: Uuid,
    pub relative_folder: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderGroup {
    pub id: Uuid,
    pub name: String,
    pub folders: Vec<FolderReference>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceRuleAction {
    Include,
    Exclude,
}

impl SourceRuleAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Include => "include",
            Self::Exclude => "exclude",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceIndexRule {
    pub id: Uuid,
    pub source_id: Uuid,
    pub relative_folder: PathBuf,
    pub action: SourceRuleAction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RulePreview {
    pub source_id: Uuid,
    pub supported_media_count: u64,
    pub indexed_items_affected: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueLaneSnapshot {
    pub paused: bool,
    pub queued: u64,
    pub active: u64,
    pub completed: u64,
    pub skipped: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSnapshot {
    pub local: QueueLaneSnapshot,
    pub embedding: QueueLaneSnapshot,
    pub sources: Vec<Source>,
    pub active_issue_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexFailure {
    pub id: Uuid,
    pub source_id: Uuid,
    pub source_name: String,
    pub media_id: Option<Uuid>,
    pub relative_path: Option<PathBuf>,
    pub stage: String,
    pub category: String,
    pub diagnostic_code: String,
    pub retryable: bool,
    pub occurrence_count: u64,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub file_size: Option<u64>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolution: Option<String>,
    pub error: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OperationStatus {
    Running,
    Completed,
    Failed,
    Canceled,
    Interrupted,
}

impl OperationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Interrupted => "interrupted",
        }
    }
}

impl TryFrom<&str> for OperationStatus {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "running" => Ok(Self::Running),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "canceled" => Ok(Self::Canceled),
            "interrupted" => Ok(Self::Interrupted),
            _ => Err(format!("unknown operation status: {value}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub id: Uuid,
    pub kind: String,
    pub source_id: Option<Uuid>,
    pub status: OperationStatus,
    pub total_items: u64,
    pub completed_items: u64,
    pub failed_items: u64,
    pub current_path: Option<PathBuf>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub offset: u32,
    pub limit: u32,
}

/// Public asset terminology used by the frontend-facing command layer. The
/// aliases keep the persisted prototype names compatible with existing data.
pub type CatalogAsset = MediaItem;
pub type AssetSummary = MediaSummary;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingUnitSummary {
    pub id: Uuid,
    pub kind: EmbeddingKind,
    pub representation: String,
    pub source_role: String,
    pub modality: String,
    pub scope: String,
    pub ordinal: u32,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub status: String,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingCoverage {
    pub required: u32,
    pub ready: u32,
    pub pending: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaIndexingDetail {
    pub media_id: Uuid,
    pub coverage: EmbeddingCoverage,
    pub units: Vec<EmbeddingUnitSummary>,
}
