use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
};

use chrono::{DateTime, FixedOffset, Utc};
use rusqlite::{params, types::Type, OptionalExtension, Row};
use uuid::Uuid;

use crate::{
    config::{MODEL_ID, PROMPT_VERSION, VECTOR_RERANK_MULTIPLIER},
    database::Database,
    domain::{
        EmbeddingCoverage, EmbeddingKind, EmbeddingTransform, EmbeddingUnitSummary, FolderGroup,
        FolderReference, IndexFailure, IndexStatus, MediaAvailability, MediaIndexingDetail,
        MediaItem, MediaSummary, MediaType, NoteEmbeddingState, Operation, OperationStatus, Page,
        QueueLaneSnapshot, QueueSnapshot, RulePreview, Source, SourceAvailability, SourceIndexRule,
        SourceRuleAction, VisualKind,
    },
    embed::batch::{
        EmbeddingBatchItem, EmbeddingBatchItemInput, EmbeddingBatchJob, EmbeddingBatchMode,
        EmbeddingBatchState,
    },
    error::{RecallError, Result},
};

#[derive(Debug, Clone)]
pub struct CatalogRepository {
    database: Arc<Database>,
}

#[derive(Debug, Clone, Default)]
pub struct ApiTokenUsage {
    pub text_tokens: u64,
    pub image_tokens: u64,
    pub audio_tokens: u64,
    pub video_tokens: u64,
    pub other_tokens: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiUsageTotals {
    pub estimated_cost_usd: f64,
    pub request_count: u64,
    pub token_count: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiUsageSummary {
    pub all_time: ApiUsageTotals,
    pub this_month: ApiUsageTotals,
    pub today: ApiUsageTotals,
    pub tracked_since: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DiscoveredMedia {
    pub relative_path: PathBuf,
    pub filename: String,
    pub mime_type: String,
    pub media_type: MediaType,
    pub source_format: String,
    pub file_size: u64,
    pub modified_at: DateTime<Utc>,
    pub content_hash: String,
    pub fingerprint_unchanged: bool,
}

#[derive(Debug, Clone)]
pub struct KnownFile {
    pub file_size: u64,
    pub modified_at: String,
    pub content_hash: String,
}

#[derive(Debug, Clone)]
pub struct RankedRow {
    pub media_row_id: i64,
    pub embedding_unit_id: Uuid,
    pub representation: String,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub _distance: f32,
}

#[derive(Debug, Clone)]
pub struct EmbeddingUnitInput<'a> {
    pub kind: EmbeddingKind,
    pub representation: &'a str,
    pub source_role: &'a str,
    pub modality: &'a str,
    pub scope: &'a str,
    pub ordinal: u32,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub input_mime_type: &'a str,
    pub input_hash: &'a str,
    pub transform: EmbeddingTransform,
    pub strategy_version: u32,
}

pub struct CatalogAnalysis<'a> {
    pub captured_at: DateTime<FixedOffset>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_seconds: Option<f64>,
    pub camera: Option<&'a str>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub thumbnail_path: Option<&'a Path>,
    pub preview_path: Option<&'a Path>,
    pub visual_kind: VisualKind,
    pub frame_count: Option<u32>,
    pub embedding_mime_type: &'a str,
    pub embedding_transform: EmbeddingTransform,
    pub embedding_duration_seconds: Option<f64>,
    pub embedding_truncated: bool,
    pub title: Option<&'a str>,
    pub artist: Option<&'a str>,
    pub album: Option<&'a str>,
    pub album_artist: Option<&'a str>,
    pub genre: Option<&'a str>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    pub audio_codec: Option<&'a str>,
    pub sample_rate: Option<u32>,
    pub channel_count: Option<u32>,
    pub bit_rate: Option<u64>,
}

impl CatalogRepository {
    pub fn new(database: Arc<Database>) -> Self {
        Self { database }
    }

    pub fn embedding_dimensions(&self) -> usize {
        self.database.embedding_dimensions()
    }

    pub fn set_embedding_dimensions(
        &self,
        dimensions: usize,
    ) -> Result<crate::database::DimensionChange> {
        self.database.set_embedding_dimensions(dimensions)
    }

    pub fn record_api_usage(
        &self,
        event_key: &str,
        request_kind: &str,
        billing_mode: &str,
        request_count: usize,
        usage: &ApiTokenUsage,
    ) -> Result<()> {
        if request_count == 0 || !matches!(billing_mode, "standard" | "batch") {
            return Err(RecallError::InvalidInput("invalid API usage event".into()));
        }
        let connection = self.database.connect()?;
        connection.execute(
            "INSERT OR IGNORE INTO api_usage_events(
                event_key, model, request_kind, billing_mode, request_count,
                text_tokens, image_tokens, audio_tokens, video_tokens, other_tokens, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                event_key,
                MODEL_ID,
                request_kind,
                billing_mode,
                request_count as i64,
                usage.text_tokens as i64,
                usage.image_tokens as i64,
                usage.audio_tokens as i64,
                usage.video_tokens as i64,
                usage.other_tokens as i64,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn api_usage_summary(&self) -> Result<ApiUsageSummary> {
        let connection = self.database.connect()?;
        let all_time = usage_totals(&connection, "1 = 1")?;
        let this_month = usage_totals(
            &connection,
            "created_at >= strftime('%Y-%m-%dT%H:%M:%SZ', 'now', 'localtime', 'start of month', 'utc')",
        )?;
        let today = usage_totals(
            &connection,
            "created_at >= strftime('%Y-%m-%dT%H:%M:%SZ', 'now', 'localtime', 'start of day', 'utc')",
        )?;
        let tracked_since =
            connection.query_row("SELECT MIN(created_at) FROM api_usage_events", [], |row| {
                row.get(0)
            })?;
        Ok(ApiUsageSummary {
            all_time,
            this_month,
            today,
            tracked_since,
        })
    }

    pub fn add_source(&self, path: &Path) -> Result<Source> {
        if !path.is_dir() {
            return Err(RecallError::InvalidInput(
                "The selected source must be an existing directory".into(),
            ));
        }
        let root_path = path.canonicalize()?;
        let name = root_path
            .file_name()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty())
            .unwrap_or("Media")
            .to_string();
        let source = Source {
            id: Uuid::new_v4(),
            name,
            root_path,
            created_at: Utc::now(),
            last_scanned_at: None,
            availability: SourceAvailability::Online,
            last_reconciled_at: None,
            last_monitor_error: None,
            watch_active: false,
            indexing_paused: false,
            indexing_priority: 0,
        };
        let connection = self.database.connect()?;
        connection
            .execute(
                "INSERT INTO sources(id, name, root_path, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![
                    source.id.to_string(),
                    source.name,
                    source.root_path.to_string_lossy(),
                    source.created_at.to_rfc3339(),
                ],
            )
            .map_err(|error| match error {
                rusqlite::Error::SqliteFailure(ref inner, _)
                    if inner.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    RecallError::InvalidInput("That source folder is already registered".into())
                }
                other => other.into(),
            })?;
        Ok(source)
    }

    pub fn list_sources(&self) -> Result<Vec<Source>> {
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT id, name, root_path, created_at, last_scanned_at, availability,
                    last_reconciled_at, last_monitor_error, watch_active, indexing_paused,
                    indexing_priority
             FROM sources ORDER BY created_at",
        )?;
        let rows = statement.query_map([], row_to_source)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn get_source(&self, id: Uuid) -> Result<Source> {
        let connection = self.database.connect()?;
        connection
            .query_row(
                "SELECT id, name, root_path, created_at, last_scanned_at, availability,
                        last_reconciled_at, last_monitor_error, watch_active, indexing_paused,
                        indexing_priority
                 FROM sources WHERE id = ?1",
                [id.to_string()],
                row_to_source,
            )
            .optional()?
            .ok_or_else(|| RecallError::NotFound(format!("source {id}")))
    }

    pub fn source_fingerprints(&self, id: Uuid) -> Result<HashMap<PathBuf, KnownFile>> {
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT relative_path, file_size, modified_at, content_hash
             FROM media_items WHERE source_id = ?1",
        )?;
        let rows = statement.query_map([id.to_string()], |row| {
            Ok((
                PathBuf::from(row.get::<_, String>(0)?),
                KnownFile {
                    file_size: row.get(1)?,
                    modified_at: row.get(2)?,
                    content_hash: row.get(3)?,
                },
            ))
        })?;
        rows.collect::<rusqlite::Result<HashMap<_, _>>>()
            .map_err(Into::into)
    }

    pub fn mark_unchanged_ready_for_scan(
        &self,
        source_id: Uuid,
        scan_generation: i64,
        candidates: &[&DiscoveredMedia],
        strategy_version: u32,
    ) -> Result<HashSet<PathBuf>> {
        if candidates.is_empty() {
            return Ok(HashSet::new());
        }

        let mut connection = self.database.connect()?;
        let now = Utc::now().to_rfc3339();
        let dimensions = self.embedding_dimensions() as i64;
        let transaction = connection.transaction()?;
        transaction.execute_batch(
            "CREATE TEMP TABLE scan_unchanged_candidates(
                 relative_path TEXT PRIMARY KEY,
                 filename TEXT NOT NULL,
                 mime_type TEXT NOT NULL,
                 media_type TEXT NOT NULL,
                 source_format TEXT NOT NULL,
                 file_size INTEGER NOT NULL,
                 modified_at TEXT NOT NULL,
                 content_hash TEXT NOT NULL
             ) WITHOUT ROWID;",
        )?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO scan_unchanged_candidates(
                     relative_path, filename, mime_type, media_type, source_format,
                     file_size, modified_at, content_hash
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for candidate in candidates {
                insert.execute(params![
                    candidate.relative_path.to_string_lossy(),
                    candidate.filename,
                    candidate.mime_type,
                    candidate.media_type.as_str(),
                    candidate.source_format,
                    candidate.file_size,
                    candidate.modified_at.to_rfc3339(),
                    candidate.content_hash,
                ])?;
            }
        }

        let skipped = {
            let mut statement = transaction.prepare(
                "WITH vector_state AS (
                     SELECT media.row_id AS media_row_id,
                            COUNT(embeddings.row_id) AS all_vectors,
                            COALESCE(SUM(CASE
                                WHEN embeddings.model = ?1
                                 AND embeddings.dimensions = ?2
                                 AND embeddings.prompt_version = ?3
                                THEN 1 ELSE 0 END), 0) AS current_vectors,
                            COALESCE(SUM(CASE WHEN content.embedding_row_id IS NOT NULL
                                              THEN 1 ELSE 0 END), 0) +
                            COALESCE(SUM(CASE WHEN metadata.embedding_row_id IS NOT NULL
                                              THEN 1 ELSE 0 END), 0) AS stored_vectors
                     FROM media_items media
                     JOIN scan_unchanged_candidates candidate
                       ON candidate.relative_path = media.relative_path
                      AND candidate.filename = media.filename
                      AND candidate.mime_type = media.mime_type
                      AND candidate.media_type = media.media_type
                      AND candidate.source_format = media.source_format
                      AND candidate.file_size = media.file_size
                      AND candidate.modified_at = media.modified_at
                      AND candidate.content_hash = media.content_hash
                     JOIN embedding_units units ON units.media_row_id = media.row_id
                     LEFT JOIN embeddings ON embeddings.unit_row_id = units.row_id
                     LEFT JOIN content_vectors content
                            ON content.embedding_row_id = embeddings.row_id
                     LEFT JOIN metadata_vectors metadata
                            ON metadata.embedding_row_id = embeddings.row_id
                     WHERE media.source_id = ?7
                       AND units.strategy_version = ?4
                       AND media.index_status = 'ready'
                       AND media.source_format != 'unknown'
                     GROUP BY media.row_id
                 )
                 UPDATE media_items
                    SET availability = 'available', missing_since = NULL,
                        last_seen_generation = ?5, updated_at = ?6
                  WHERE row_id IN (
                      SELECT state.media_row_id
                        FROM vector_state state
                       WHERE state.current_vectors >= 2
                         AND state.current_vectors = state.all_vectors
                         AND state.stored_vectors = state.current_vectors
                  )
                 RETURNING relative_path",
            )?;
            let rows = statement
                .query_map(
                    params![
                        MODEL_ID,
                        dimensions,
                        PROMPT_VERSION,
                        strategy_version,
                        scan_generation,
                        now,
                        source_id.to_string(),
                    ],
                    |row| Ok(PathBuf::from(row.get::<_, String>(0)?)),
                )?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            rows
        };
        let invalidated = transaction.execute(
            "UPDATE media_items
                SET index_status = 'pending', index_error = NULL, updated_at = ?3
              WHERE source_id = ?1 AND index_status = 'ready'
                AND relative_path IN (SELECT relative_path FROM scan_unchanged_candidates)
                AND NOT EXISTS (
                    SELECT 1 FROM embedding_units units
                     WHERE units.media_row_id = media_items.row_id
                       AND units.strategy_version = ?2
                )",
            params![source_id.to_string(), strategy_version, now],
        )?;
        let removed_units = transaction.execute(
            "DELETE FROM embedding_units
              WHERE strategy_version != ?2
                AND media_row_id IN (
                    SELECT media.row_id FROM media_items media
                    JOIN scan_unchanged_candidates candidate
                      ON candidate.relative_path = media.relative_path
                   WHERE media.source_id = ?1
                )",
            params![source_id.to_string(), strategy_version],
        )?;
        if removed_units > 0 {
            transaction.execute(
                "UPDATE vector_index_state SET dirty = 1, updated_at = ?1",
                [&now],
            )?;
        }
        tracing::info!(
            source_id = %source_id,
            strategy_version,
            invalidated,
            removed_units,
            "superseded embedding strategies reconciled"
        );
        transaction.commit()?;
        Ok(skipped)
    }

    pub fn record_source_monitor_error(
        &self,
        id: Uuid,
        message: &str,
        offline: bool,
    ) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE sources SET availability = ?2, last_monitor_error = ?3 WHERE id = ?1",
            params![
                id.to_string(),
                if offline { "offline" } else { "degraded" },
                message,
            ],
        )?;
        Ok(())
    }

    pub fn remove_source(&self, id: Uuid) -> Result<()> {
        let connection = self.database.connect()?;
        let media_rows = {
            let mut statement = connection.prepare(
                "SELECT row_id, thumbnail_path, preview_path FROM media_items WHERE source_id = ?1",
            )?;
            let rows = statement
                .query_map([id.to_string()], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let vectors_changed = !media_rows.is_empty();
        let mut connection = connection;
        let transaction = connection.transaction()?;
        if !media_rows.is_empty() {
            transaction.execute(
                "UPDATE vector_index_state SET dirty = 1, updated_at = ?1",
                [Utc::now().to_rfc3339()],
            )?;
        }
        transaction.execute("DELETE FROM sources WHERE id = ?1", [id.to_string()])?;
        transaction.commit()?;
        for (_, thumbnail, preview) in media_rows {
            for path in [thumbnail, preview].into_iter().flatten() {
                if let Err(error) = std::fs::remove_file(&path) {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        tracing::warn!(error = %error, "could not remove source thumbnail");
                    }
                }
            }
        }
        if vectors_changed {
            if let Err(error) = self.rebuild_vector_indexes() {
                tracing::warn!(error = %error, "could not refresh vector acceleration after source removal");
            }
        }
        Ok(())
    }

    pub fn list_media(
        &self,
        source_id: Option<Uuid>,
        media_type: Option<MediaType>,
        offset: u32,
        limit: u32,
    ) -> Result<Page<MediaSummary>> {
        self.list_media_with_availability(
            source_id,
            media_type,
            MediaAvailability::Available,
            offset,
            limit,
        )
    }

    pub fn list_media_scoped(
        &self,
        source_id: Option<Uuid>,
        group_id: Option<Uuid>,
        media_type: Option<MediaType>,
        offset: u32,
        limit: u32,
    ) -> Result<Page<MediaSummary>> {
        let Some(group_id) = group_id else {
            return self.list_media(source_id, media_type, offset, limit);
        };
        let group = self.get_folder_group(group_id)?;
        let all = self.list_media(source_id, media_type, 0, 100_000)?;
        let items = all
            .items
            .into_iter()
            .filter(|item| {
                group.folders.iter().any(|folder| {
                    folder.source_id == item.source_id
                        && path_is_within(&item.relative_path, &folder.relative_folder)
                })
            })
            .collect::<Vec<_>>();
        let total = items.len() as u64;
        Ok(Page {
            items: items
                .into_iter()
                .skip(offset as usize)
                .take(limit as usize)
                .collect(),
            total,
            offset,
            limit,
        })
    }

    pub fn list_missing_media(
        &self,
        source_id: Option<Uuid>,
        media_type: Option<MediaType>,
        offset: u32,
        limit: u32,
    ) -> Result<Page<MediaSummary>> {
        self.list_media_with_availability(
            source_id,
            media_type,
            MediaAvailability::Missing,
            offset,
            limit,
        )
    }

    fn list_media_with_availability(
        &self,
        source_id: Option<Uuid>,
        media_type: Option<MediaType>,
        availability: MediaAvailability,
        offset: u32,
        limit: u32,
    ) -> Result<Page<MediaSummary>> {
        let connection = self.database.connect()?;
        let source = source_id.map(|id| id.to_string());
        let kind = media_type.map(|value| value.as_str());
        let availability = availability.as_str();
        let total = connection.query_row(
            "SELECT COUNT(*) FROM media_items
             WHERE availability = ?3 AND in_scope = 1
               AND (?1 IS NULL OR source_id = ?1) AND (?2 IS NULL OR media_type = ?2)",
            params![source, kind, availability],
            |row| row.get::<_, u64>(0),
        )?;
        let mut statement = connection.prepare(
            "SELECT id, source_id, filename, relative_path, mime_type, media_type,
                    source_format, visual_kind, frame_count, captured_at, width, height,
                    duration_seconds, title, artist, album, thumbnail_path, preview_path, embedding_mime_type,
                    embedding_transform, embedding_duration_seconds, embedding_truncated,
                    index_status, index_error, availability, missing_since, in_scope, user_note,
                    note_embedding_state
             FROM media_items
             WHERE availability = ?5 AND in_scope = 1
               AND (?1 IS NULL OR source_id = ?1) AND (?2 IS NULL OR media_type = ?2)
             ORDER BY COALESCE(captured_at, modified_at) DESC, filename
             LIMIT ?3 OFFSET ?4",
        )?;
        let rows = statement.query_map(
            params![source, kind, limit, offset, availability],
            row_to_media_summary,
        )?;
        Ok(Page {
            items: rows.collect::<rusqlite::Result<Vec<_>>>()?,
            total,
            offset,
            limit,
        })
    }

    pub fn get_media(&self, id: Uuid) -> Result<MediaItem> {
        let connection = self.database.connect()?;
        connection
            .query_row(
                "SELECT row_id, id, source_id, relative_path, filename, mime_type, media_type,
                        source_format, visual_kind, frame_count, file_size, modified_at,
                        content_hash, captured_at, width, height, duration_seconds, camera,
                        latitude, longitude, title, artist, album, album_artist, genre,
                        track_number, disc_number, year, audio_codec, sample_rate, channel_count,
                        bit_rate, thumbnail_path, preview_path, embedding_mime_type,
                        embedding_transform, embedding_duration_seconds, embedding_truncated,
                        index_status, index_error, availability, missing_since, content_revision,
                        in_scope, user_note, note_revision, note_updated_at, note_embedding_state
                 FROM media_items WHERE id = ?1",
                [id.to_string()],
                row_to_media_item,
            )
            .optional()?
            .ok_or_else(|| RecallError::NotFound(format!("media {id}")))
    }

    pub fn get_media_indexing(&self, id: Uuid) -> Result<MediaIndexingDetail> {
        let media = self.get_media(id)?;
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT id, kind, representation, source_role, modality, scope, ordinal,
                    start_ms, end_ms, status, last_error
             FROM embedding_units WHERE media_row_id = ?1
             ORDER BY kind, representation, ordinal",
        )?;
        let units = statement
            .query_map([media.row_id], |row| {
                let kind_value: String = row.get(1)?;
                let kind = EmbeddingKind::try_from(kind_value.as_str()).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        Type::Text,
                        Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
                    )
                })?;
                Ok(EmbeddingUnitSummary {
                    id: parse_uuid(row.get::<_, String>(0)?, 0)?,
                    kind,
                    representation: row.get(2)?,
                    source_role: row.get(3)?,
                    modality: row.get(4)?,
                    scope: row.get(5)?,
                    ordinal: row.get(6)?,
                    start_ms: row.get::<_, Option<i64>>(7)?.map(|value| value as u64),
                    end_ms: row.get::<_, Option<i64>>(8)?.map(|value| value as u64),
                    status: row.get(9)?,
                    last_error: row.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let coverage = units.iter().fold(
            EmbeddingCoverage {
                required: 0,
                ready: 0,
                pending: 0,
                failed: 0,
            },
            |mut coverage, unit| {
                coverage.required += 1;
                match unit.status.as_str() {
                    "ready" => coverage.ready += 1,
                    "failed" => coverage.failed += 1,
                    _ => coverage.pending += 1,
                }
                coverage
            },
        );
        Ok(MediaIndexingDetail {
            media_id: id,
            coverage,
            units,
        })
    }

    pub fn invalidate_media(&self, id: Uuid) -> Result<Uuid> {
        let item = self.get_media(id)?;
        let mut connection = self.database.connect()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "DELETE FROM embedding_units WHERE media_row_id = ?1",
            [item.row_id],
        )?;
        transaction.execute(
            "UPDATE media_items SET index_status = 'pending', index_error = NULL, updated_at = ?2 WHERE id = ?1",
            params![id.to_string(), Utc::now().to_rfc3339()],
        )?;
        transaction.execute(
            "UPDATE vector_index_state SET dirty = 1, updated_at = ?1",
            [Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
        Ok(item.source_id)
    }

    pub fn absolute_media_path(&self, id: Uuid) -> Result<PathBuf> {
        let connection = self.database.connect()?;
        let (root, relative): (String, String) = connection
            .query_row(
                "SELECT sources.root_path, media_items.relative_path
                 FROM media_items JOIN sources ON sources.id = media_items.source_id
                 WHERE media_items.id = ?1",
                [id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| RecallError::NotFound(format!("media {id}")))?;
        checked_source_path(Path::new(&root), Path::new(&relative))
    }

    pub fn display_media_path(&self, id: Uuid) -> Result<PathBuf> {
        let connection = self.database.connect()?;
        let preview: Option<String> = connection
            .query_row(
                "SELECT preview_path FROM media_items WHERE id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| RecallError::NotFound(format!("media {id}")))?;
        if let Some(preview) = preview.map(PathBuf::from).filter(|path| path.is_file()) {
            return Ok(preview);
        }
        self.absolute_media_path(id)
    }

    #[cfg(test)]
    pub fn upsert_discovered(&self, source_id: Uuid, media: &DiscoveredMedia) -> Result<MediaItem> {
        self.upsert_discovered_for_scan(source_id, media, None)
    }

    pub fn upsert_discovered_for_scan(
        &self,
        source_id: Uuid,
        media: &DiscoveredMedia,
        scan_generation: Option<i64>,
    ) -> Result<MediaItem> {
        let mut connection = self.database.connect()?;
        let embedding_dimensions = self.embedding_dimensions();
        let now = Utc::now().to_rfc3339();
        #[cfg(target_os = "windows")]
        {
            let case_match: Option<(i64, String)> = connection
                .query_row(
                    "SELECT row_id, relative_path FROM media_items
                     WHERE source_id = ?1 AND relative_path = ?2 COLLATE NOCASE",
                    params![source_id.to_string(), media.relative_path.to_string_lossy()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((row_id, _stored_path)) = case_match.filter(|(_, stored_path)| {
                stored_path != media.relative_path.to_string_lossy().as_ref()
            }) {
                let transaction = connection.transaction()?;
                transaction.execute(
                    "DELETE FROM embedding_units WHERE media_row_id = ?1 AND kind = 'metadata'",
                    [row_id],
                )?;
                transaction.execute(
                    "UPDATE media_items SET relative_path = ?2, filename = ?3,
                            availability = 'available', missing_since = NULL,
                            last_seen_generation = COALESCE(?4, last_seen_generation),
                            index_status = CASE
                              WHEN EXISTS(SELECT 1 FROM embedding_units
                                          WHERE media_row_id = ?1 AND kind = 'content' AND status = 'ready')
                              THEN 'partial' ELSE 'pending' END,
                            index_error = NULL, updated_at = ?5
                     WHERE row_id = ?1",
                    params![
                        row_id,
                        media.relative_path.to_string_lossy(),
                        media.filename,
                        scan_generation,
                        now,
                    ],
                )?;
                transaction.execute(
                    "UPDATE vector_index_state SET dirty = 1, updated_at = ?1",
                    [&now],
                )?;
                transaction.commit()?;
                tracing::debug!(row_id, "preserved a case-only Windows rename");
            }
        }
        let mut existing: Option<(i64, String, u64, String, String, String, String)> = connection
            .query_row(
                "SELECT row_id, id, file_size, modified_at, content_hash, index_status, source_format
                 FROM media_items
                 WHERE source_id = ?1 AND relative_path = ?2",
                params![source_id.to_string(), media.relative_path.to_string_lossy()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .optional()?;

        // A full reconciliation can recover a rename even when the platform watcher
        // delivered it as unrelated remove/create events. Only relocate an exact,
        // unique hash+size match whose old path no longer exists. This also
        // preserves identity for a move between two registered sources.
        if existing.is_none() && scan_generation.is_some() {
            let mut statement = connection.prepare(
                "SELECT media_items.row_id, sources.root_path, media_items.relative_path
                 FROM media_items JOIN sources ON sources.id = media_items.source_id
                 WHERE media_items.content_hash = ?1 AND media_items.file_size = ?2",
            )?;
            let candidates = statement
                .query_map(params![media.content_hash, media.file_size], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(statement);
            let missing = candidates
                .into_iter()
                .filter(|(_, root, relative)| !Path::new(root).join(relative).is_file())
                .collect::<Vec<_>>();
            if let [(row_id, _, _)] = missing.as_slice() {
                let transaction = connection.transaction()?;
                transaction.execute(
                    "DELETE FROM embedding_units WHERE media_row_id = ?1 AND kind = 'metadata'",
                    [row_id],
                )?;
                transaction.execute(
                    "UPDATE media_items
                     SET source_id = ?2, relative_path = ?3, filename = ?4, mime_type = ?5,
                         media_type = ?6, source_format = ?7, file_size = ?8, modified_at = ?9,
                         availability = 'available', missing_since = NULL,
                         last_seen_generation = COALESCE(?10, last_seen_generation),
                         index_status = CASE
                           WHEN EXISTS(SELECT 1 FROM embedding_units
                                       WHERE media_row_id = ?1 AND kind = 'content' AND status = 'ready')
                           THEN 'partial' ELSE 'pending' END,
                         index_error = NULL, updated_at = ?11
                     WHERE row_id = ?1",
                    params![
                        row_id,
                        source_id.to_string(),
                        media.relative_path.to_string_lossy(),
                        media.filename,
                        media.mime_type,
                        media.media_type.as_str(),
                        media.source_format,
                        media.file_size,
                        media.modified_at.to_rfc3339(),
                        scan_generation,
                        now,
                    ],
                )?;
                transaction.execute(
                    "UPDATE vector_index_state SET dirty = 1, updated_at = ?1",
                    [&now],
                )?;
                transaction.commit()?;
                existing = connection
                    .query_row(
                        "SELECT row_id, id, file_size, modified_at, content_hash, index_status, source_format
                         FROM media_items WHERE source_id = ?1 AND relative_path = ?2",
                        params![source_id.to_string(), media.relative_path.to_string_lossy()],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
                    )
                    .optional()?;
            }
        }

        let id = existing
            .as_ref()
            .and_then(|(_, id, _, _, _, _, _)| Uuid::parse_str(id).ok())
            .unwrap_or_else(Uuid::new_v4);
        let file_unchanged = existing
            .as_ref()
            .map(|(_, _, size, modified, hash, _, _)| {
                *size == media.file_size
                    && modified == &media.modified_at.to_rfc3339()
                    && hash == &media.content_hash
            })
            .unwrap_or(false);
        let (current_vectors, all_vectors, stored_vectors) =
            if let Some((row_id, _, _, _, _, _, _)) = &existing {
                connection.query_row(
                    "SELECT
                    COALESCE(SUM(CASE WHEN embeddings.model = ?2 AND embeddings.dimensions = ?3
                        AND embeddings.prompt_version = ?4 THEN 1 ELSE 0 END), 0),
                    COUNT(embeddings.row_id),
                    (SELECT COUNT(*) FROM (
                        SELECT content.embedding_row_id FROM content_vectors content
                        JOIN embeddings e ON e.row_id = content.embedding_row_id
                        JOIN embedding_units u ON u.row_id = e.unit_row_id
                        WHERE u.media_row_id = ?1
                        UNION ALL
                        SELECT metadata.embedding_row_id FROM metadata_vectors metadata
                        JOIN embeddings e ON e.row_id = metadata.embedding_row_id
                        JOIN embedding_units u ON u.row_id = e.unit_row_id
                        WHERE u.media_row_id = ?1
                    ))
                 FROM embedding_units units
                 LEFT JOIN embeddings ON embeddings.unit_row_id = units.row_id
                 WHERE units.media_row_id = ?1",
                    params![
                        row_id,
                        MODEL_ID,
                        embedding_dimensions as i64,
                        PROMPT_VERSION
                    ],
                    |row| {
                        Ok((
                            row.get::<_, u32>(0)?,
                            row.get::<_, u32>(1)?,
                            row.get::<_, u32>(2)?,
                        ))
                    },
                )?
            } else {
                (0, 0, 0)
            };
        let vectors_compatible = current_vectors == all_vectors;
        let ready_is_consistent = existing
            .as_ref()
            .map(|(_, _, _, _, _, status, source_format)| {
                source_format != "unknown"
                    && (status != "ready"
                        || (current_vectors >= 2 && stored_vectors == current_vectors))
            })
            .unwrap_or(true);
        let preserve_state = file_unchanged && vectors_compatible && ready_is_consistent;

        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT INTO media_items(
                id, source_id, relative_path, filename, mime_type, media_type, source_format,
                visual_kind, file_size, modified_at, content_hash, index_status, created_at, updated_at,
                availability, last_seen_generation
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'unknown', ?8, ?9, ?10, 'pending', ?11, ?11,
                       'available', COALESCE(?13, 0))
             ON CONFLICT(source_id, relative_path) DO UPDATE SET
                filename = excluded.filename,
                mime_type = excluded.mime_type,
                media_type = excluded.media_type,
                source_format = excluded.source_format,
                file_size = excluded.file_size,
                modified_at = excluded.modified_at,
                content_hash = excluded.content_hash,
                visual_kind = CASE WHEN ?12 THEN media_items.visual_kind ELSE 'unknown' END,
                frame_count = CASE WHEN ?12 THEN media_items.frame_count ELSE NULL END,
                preview_path = CASE WHEN ?12 THEN media_items.preview_path ELSE NULL END,
                embedding_mime_type = CASE WHEN ?12 THEN media_items.embedding_mime_type ELSE NULL END,
                embedding_transform = CASE WHEN ?12 THEN media_items.embedding_transform ELSE 'unknown' END,
                embedding_duration_seconds = CASE WHEN ?12 THEN media_items.embedding_duration_seconds ELSE NULL END,
                embedding_truncated = CASE WHEN ?12 THEN media_items.embedding_truncated ELSE 0 END,
                index_status = CASE WHEN ?12 THEN media_items.index_status ELSE 'pending' END,
                index_error = CASE WHEN ?12 THEN media_items.index_error ELSE NULL END,
                availability = 'available',
                missing_since = NULL,
                last_seen_generation = COALESCE(?13, media_items.last_seen_generation),
                content_revision = CASE WHEN ?12 THEN media_items.content_revision
                                        ELSE media_items.content_revision + 1 END,
                updated_at = excluded.updated_at",
            params![
                id.to_string(),
                source_id.to_string(),
                media.relative_path.to_string_lossy(),
                media.filename,
                media.mime_type,
                media.media_type.as_str(),
                media.source_format,
                media.file_size,
                media.modified_at.to_rfc3339(),
                media.content_hash,
                now,
                preserve_state,
                scan_generation,
            ],
        )?;
        if let Some((row_id, _, _, _, _, _, _)) =
            existing.filter(|_| !file_unchanged || !vectors_compatible)
        {
            transaction.execute(
                "DELETE FROM embedding_units WHERE media_row_id = ?1",
                [row_id],
            )?;
            transaction.execute(
                "UPDATE vector_index_state SET dirty = 1, updated_at = ?1",
                [Utc::now().to_rfc3339()],
            )?;
        }
        transaction.commit()?;
        self.get_media(id)
    }

    pub fn embedding_presence(&self, row_id: i64) -> Result<(bool, bool)> {
        let connection = self.database.connect()?;
        let embedding_dimensions = self.embedding_dimensions();
        let present = |kind: &str, table: &str| -> Result<bool> {
            connection
                .query_row(
                    &format!(
                        "SELECT EXISTS(
                            SELECT 1 FROM embedding_units units
                            JOIN embeddings ON embeddings.unit_row_id = units.row_id
                            JOIN {table} vectors ON vectors.embedding_row_id = embeddings.row_id
                            WHERE units.media_row_id = ?1 AND units.kind = ?2
                              AND embeddings.model = ?3 AND embeddings.dimensions = ?4
                              AND embeddings.prompt_version = ?5
                         )"
                    ),
                    params![
                        row_id,
                        kind,
                        MODEL_ID,
                        embedding_dimensions as i64,
                        PROMPT_VERSION
                    ],
                    |row| row.get(0),
                )
                .map_err(Into::into)
        };
        let content = present("content", "content_vectors")?;
        let metadata = present("metadata", "metadata_vectors")?;
        Ok((content, metadata))
    }

    pub fn ensure_embedding_unit(
        &self,
        media_row_id: i64,
        input: &EmbeddingUnitInput<'_>,
    ) -> Result<(i64, bool)> {
        let mut connection = self.database.connect()?;
        let dimensions = self.embedding_dimensions();
        let existing: Option<(i64, String)> = connection
            .query_row(
                "SELECT row_id, input_hash FROM embedding_units
                 WHERE media_row_id = ?1 AND kind = ?2 AND representation = ?3
                   AND source_role = ?4 AND ordinal = ?5 AND strategy_version = ?6",
                params![
                    media_row_id,
                    input.kind.as_str(),
                    input.representation,
                    input.source_role,
                    input.ordinal,
                    input.strategy_version
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((unit_row_id, hash)) = &existing {
            if hash == input.input_hash {
                let table = vector_table(input.kind);
                let ready = connection.query_row(
                    &format!(
                        "SELECT EXISTS(
                        SELECT 1 FROM embeddings e JOIN {table} v ON v.embedding_row_id = e.row_id
                        WHERE e.unit_row_id = ?1 AND e.model = ?2 AND e.dimensions = ?3
                          AND e.prompt_version = ?4 AND e.input_hash = ?5)"
                    ),
                    params![
                        unit_row_id,
                        MODEL_ID,
                        dimensions as i64,
                        PROMPT_VERSION,
                        input.input_hash
                    ],
                    |row| row.get(0),
                )?;
                if ready {
                    return Ok((*unit_row_id, true));
                }
            }
        }
        let transaction = connection.transaction()?;
        let id = Uuid::new_v4();
        let now = Utc::now().to_rfc3339();
        transaction.execute(
            "INSERT INTO embedding_units(
                id, media_row_id, kind, representation, source_role, modality, scope, ordinal,
                start_ms, end_ms, input_mime_type, input_hash, transform, strategy_version,
                required, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 1, 'pending', ?15, ?15)
             ON CONFLICT(media_row_id, kind, representation, source_role, ordinal, strategy_version)
             DO UPDATE SET modality = excluded.modality, scope = excluded.scope,
                start_ms = excluded.start_ms, end_ms = excluded.end_ms,
                input_mime_type = excluded.input_mime_type,
                transform = excluded.transform, status = 'pending', last_error = NULL,
                updated_at = excluded.updated_at",
            params![id.to_string(), media_row_id, input.kind.as_str(), input.representation,
                input.source_role, input.modality, input.scope, input.ordinal,
                input.start_ms.map(|v| v as i64), input.end_ms.map(|v| v as i64),
                input.input_mime_type, input.input_hash, input.transform.as_str(),
                input.strategy_version, now],
        )?;
        let unit_row_id: i64 = transaction.query_row(
            "SELECT row_id FROM embedding_units WHERE media_row_id = ?1 AND kind = ?2
             AND representation = ?3 AND source_role = ?4 AND ordinal = ?5 AND strategy_version = ?6",
            params![media_row_id, input.kind.as_str(), input.representation, input.source_role,
                input.ordinal, input.strategy_version], |row| row.get(0))?;
        transaction.commit()?;
        Ok((unit_row_id, false))
    }

    pub fn update_analysis(&self, id: Uuid, analysis: CatalogAnalysis<'_>) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE media_items SET captured_at = ?2, width = ?3, height = ?4,
                    duration_seconds = ?5, camera = ?6, latitude = ?7, longitude = ?8,
                    thumbnail_path = ?9, preview_path = ?10, visual_kind = ?11,
                    frame_count = ?12, embedding_mime_type = ?13,
                    embedding_transform = ?14, embedding_duration_seconds = ?15,
                    embedding_truncated = ?16, title = ?17, artist = ?18, album = ?19,
                    album_artist = ?20, genre = ?21, track_number = ?22, disc_number = ?23,
                    year = ?24, audio_codec = ?25, sample_rate = ?26,
                    channel_count = ?27, bit_rate = ?28,
                    index_status = 'embedding_content', index_error = NULL, updated_at = ?29
             WHERE id = ?1",
            params![
                id.to_string(),
                analysis.captured_at.to_rfc3339(),
                analysis.width,
                analysis.height,
                analysis.duration_seconds,
                analysis.camera,
                analysis.latitude,
                analysis.longitude,
                analysis.thumbnail_path.map(|path| path.to_string_lossy()),
                analysis.preview_path.map(|path| path.to_string_lossy()),
                analysis.visual_kind.as_str(),
                analysis.frame_count,
                analysis.embedding_mime_type,
                analysis.embedding_transform.as_str(),
                analysis.embedding_duration_seconds,
                analysis.embedding_truncated,
                analysis.title,
                analysis.artist,
                analysis.album,
                analysis.album_artist,
                analysis.genre,
                analysis.track_number,
                analysis.disc_number,
                analysis.year,
                analysis.audio_codec,
                analysis.sample_rate,
                analysis.channel_count,
                analysis.bit_rate,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn set_status(&self, id: Uuid, status: IndexStatus, error: Option<&str>) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE media_items SET index_status = ?2, index_error = ?3, updated_at = ?4 WHERE id = ?1",
            params![id.to_string(), status.as_str(), error, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn mark_embedding_unit_failed(&self, unit_row_id: i64, error: &str) -> Result<()> {
        let mut connection = self.database.connect()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "UPDATE embedding_units SET status = 'failed', attempt_count = attempt_count + 1,
             last_error = ?2, updated_at = ?3 WHERE row_id = ?1",
            params![unit_row_id, error, Utc::now().to_rfc3339()],
        )?;
        transaction.execute(
            "UPDATE media_items SET note_embedding_state = 'failed'
             WHERE row_id = (SELECT media_row_id FROM embedding_units
                             WHERE row_id = ?1 AND kind = 'metadata')",
            [unit_row_id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub fn store_embedding(
        &self,
        media_row_id: i64,
        kind: EmbeddingKind,
        values: &[f32],
    ) -> Result<()> {
        let input_hash = format!("legacy:{media_row_id}:{}", kind.as_str());
        let input = EmbeddingUnitInput {
            kind,
            representation: if kind == EmbeddingKind::Content {
                "visual"
            } else {
                "file_metadata"
            },
            source_role: "original",
            modality: if kind == EmbeddingKind::Content {
                "image"
            } else {
                "text"
            },
            scope: "whole_file",
            ordinal: 0,
            start_ms: None,
            end_ms: None,
            input_mime_type: if kind == EmbeddingKind::Content {
                "image/jpeg"
            } else {
                "text/plain"
            },
            input_hash: &input_hash,
            transform: EmbeddingTransform::Original,
            strategy_version: 1,
        };
        let (unit_row_id, _) = self.ensure_embedding_unit(media_row_id, &input)?;
        self.store_unit_embedding(unit_row_id, kind, &input_hash, values)
    }

    pub fn store_unit_embedding(
        &self,
        unit_row_id: i64,
        kind: EmbeddingKind,
        input_hash: &str,
        values: &[f32],
    ) -> Result<()> {
        let embedding_dimensions = self.embedding_dimensions();
        if values.len() != embedding_dimensions {
            return Err(RecallError::Embedding(format!(
                "expected {embedding_dimensions} values, received {}",
                values.len()
            )));
        }
        let bytes = embedding_bytes(values);
        let table = match kind {
            EmbeddingKind::Content => "content_vectors",
            EmbeddingKind::Metadata => "metadata_vectors",
        };
        let mut connection = self.database.connect()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "DELETE FROM embeddings WHERE unit_row_id = ?1",
            [unit_row_id],
        )?;
        transaction.execute(
            "INSERT INTO embeddings(id, unit_row_id, model, dimensions, prompt_version, input_hash, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![Uuid::new_v4().to_string(), unit_row_id, MODEL_ID, embedding_dimensions as i64,
                PROMPT_VERSION, input_hash, Utc::now().to_rfc3339()],
        )?;
        let embedding_row_id = transaction.last_insert_rowid();
        transaction.execute(
            &format!("INSERT INTO {table}(embedding_row_id, embedding) VALUES (?1, ?2)"),
            params![embedding_row_id, bytes],
        )?;
        transaction.execute(
            "UPDATE vector_index_state SET dirty = 1, updated_at = ?2 WHERE kind = ?1",
            params![kind.as_str(), Utc::now().to_rfc3339()],
        )?;
        transaction.execute(
            "UPDATE embedding_units SET status = 'ready', attempt_count = attempt_count + 1,
             input_hash = ?3, last_error = NULL, updated_at = ?2 WHERE row_id = ?1",
            params![unit_row_id, Utc::now().to_rfc3339(), input_hash],
        )?;
        if kind == EmbeddingKind::Metadata {
            transaction.execute(
                "UPDATE media_items SET note_embedding_state = 'current'
                 WHERE row_id = (SELECT media_row_id FROM embedding_units WHERE row_id = ?1)",
                [unit_row_id],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn create_embedding_batch(
        &self,
        mode: EmbeddingBatchMode,
        request_fingerprint: &str,
        strategy_version: u32,
        items: &[EmbeddingBatchItemInput],
    ) -> Result<EmbeddingBatchJob> {
        if items.is_empty() {
            return Err(RecallError::InvalidInput(
                "an embedding batch must contain at least one request".into(),
            ));
        }
        let mut connection = self.database.connect()?;
        if let Some(existing) = connection
            .query_row(
                EMBEDDING_BATCH_SELECT_BY_FINGERPRINT,
                [request_fingerprint],
                row_to_embedding_batch_job,
            )
            .optional()?
        {
            return Ok(existing);
        }

        let id = Uuid::new_v4();
        let display_name = format!("recall-embedding-{id}");
        let now = Utc::now().to_rfc3339();
        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT INTO embedding_batch_jobs(
                id, display_name, mode, state, model, dimensions, prompt_version,
                strategy_version, request_count, request_fingerprint, created_at, updated_at
             ) VALUES (?1, ?2, ?3, 'preparing', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
            params![
                id.to_string(),
                display_name,
                mode.as_str(),
                MODEL_ID,
                self.embedding_dimensions() as i64,
                PROMPT_VERSION,
                strategy_version,
                items.len() as i64,
                request_fingerprint,
                now,
            ],
        )?;
        for (ordinal, item) in items.iter().enumerate() {
            transaction.execute(
                "INSERT INTO embedding_batch_items(
                    job_id, ordinal, embedding_unit_row_id, request_key, kind, input_hash, status
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'queued')",
                params![
                    id.to_string(),
                    ordinal as i64,
                    item.embedding_unit_row_id,
                    item.request_key,
                    item.kind.as_str(),
                    item.input_hash,
                ],
            )?;
            transaction.execute(
                "UPDATE embedding_units SET status = 'embedding', last_error = NULL,
                    updated_at = ?2 WHERE row_id = ?1",
                params![item.embedding_unit_row_id, now],
            )?;
        }
        transaction.commit()?;
        self.get_embedding_batch(id)
    }

    pub fn get_embedding_batch(&self, id: Uuid) -> Result<EmbeddingBatchJob> {
        let connection = self.database.connect()?;
        connection
            .query_row(
                EMBEDDING_BATCH_SELECT_BY_ID,
                [id.to_string()],
                row_to_embedding_batch_job,
            )
            .optional()?
            .ok_or_else(|| RecallError::NotFound(format!("embedding batch {id}")))
    }

    pub fn transition_embedding_batch(
        &self,
        id: Uuid,
        next: EmbeddingBatchState,
        error: Option<&str>,
    ) -> Result<EmbeddingBatchJob> {
        let current = self.get_embedding_batch(id)?;
        if !current.state.can_transition_to(next) {
            return Err(RecallError::InvalidInput(format!(
                "embedding batch cannot transition from {} to {}",
                current.state, next
            )));
        }
        let now = Utc::now().to_rfc3339();
        let completed_at = next.is_terminal().then_some(now.as_str());
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE embedding_batch_jobs SET state = ?2, last_error = ?3,
                updated_at = ?4, completed_at = COALESCE(?5, completed_at) WHERE id = ?1",
            params![id.to_string(), next.as_str(), error, now, completed_at],
        )?;
        self.get_embedding_batch(id)
    }

    pub fn mark_embedding_batch_submitted(
        &self,
        id: Uuid,
        provider_job_name: &str,
        input_file_name: Option<&str>,
    ) -> Result<EmbeddingBatchJob> {
        let current = self.get_embedding_batch(id)?;
        if !current
            .state
            .can_transition_to(EmbeddingBatchState::Submitted)
        {
            return Err(RecallError::InvalidInput(format!(
                "embedding batch cannot be submitted from {}",
                current.state
            )));
        }
        let now = Utc::now().to_rfc3339();
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE embedding_batch_jobs SET state = 'submitted', provider_job_name = ?2,
                input_file_name = ?3, submitted_at = COALESCE(submitted_at, ?4),
                updated_at = ?4, last_error = NULL WHERE id = ?1",
            params![id.to_string(), provider_job_name, input_file_name, now],
        )?;
        self.get_embedding_batch(id)
    }

    pub fn recoverable_embedding_batches(&self) -> Result<Vec<EmbeddingBatchJob>> {
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT id, provider_job_name, display_name, mode, state, model, dimensions,
                    prompt_version, strategy_version, request_count, request_fingerprint,
                    input_file_name, output_file_name, last_error
             FROM embedding_batch_jobs
             WHERE state NOT IN ('failed', 'canceled', 'expired', 'completed')
             ORDER BY created_at",
        )?;
        let jobs = statement
            .query_map([], row_to_embedding_batch_job)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(RecallError::from)?;
        Ok(jobs)
    }

    pub fn list_embedding_batches(&self) -> Result<Vec<EmbeddingBatchJob>> {
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT id, provider_job_name, display_name, mode, state, model, dimensions,
                    prompt_version, strategy_version, request_count, request_fingerprint,
                    input_file_name, output_file_name, last_error
             FROM embedding_batch_jobs ORDER BY created_at DESC LIMIT 100",
        )?;
        let jobs = statement
            .query_map([], row_to_embedding_batch_job)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(jobs)
    }

    pub fn embedding_batch_items(&self, id: Uuid) -> Result<Vec<EmbeddingBatchItem>> {
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT ordinal, embedding_unit_row_id, request_key, kind, input_hash,
                    status, last_error
             FROM embedding_batch_items WHERE job_id = ?1 ORDER BY ordinal",
        )?;
        let items = statement
            .query_map([id.to_string()], |row| {
                let kind_value: String = row.get(3)?;
                let kind = EmbeddingKind::try_from(kind_value.as_str()).map_err(|error| {
                    conversion_error(3, Type::Text, std::io::Error::other(error))
                })?;
                Ok(EmbeddingBatchItem {
                    ordinal: row.get::<_, i64>(0)? as usize,
                    embedding_unit_row_id: row.get(1)?,
                    request_key: row.get(2)?,
                    kind,
                    input_hash: row.get(4)?,
                    status: row.get(5)?,
                    last_error: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn mark_embedding_batch_item(
        &self,
        job_id: Uuid,
        ordinal: usize,
        status: &str,
        error: Option<&str>,
    ) -> Result<()> {
        if !matches!(status, "succeeded" | "failed" | "imported" | "stale") {
            return Err(RecallError::InvalidInput(format!(
                "invalid embedding batch item state: {status}"
            )));
        }
        let connection = self.database.connect()?;
        let updated = connection.execute(
            "UPDATE embedding_batch_items SET status = ?3, last_error = ?4
             WHERE job_id = ?1 AND ordinal = ?2",
            params![job_id.to_string(), ordinal as i64, status, error],
        )?;
        if updated == 0 {
            return Err(RecallError::NotFound(format!(
                "embedding batch item {job_id}/{ordinal}"
            )));
        }
        Ok(())
    }

    pub fn embedding_unit_accepts_result(
        &self,
        unit_row_id: i64,
        input_hash: &str,
    ) -> Result<bool> {
        let connection = self.database.connect()?;
        connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM embedding_units
                 WHERE row_id = ?1 AND input_hash = ?2 AND status = 'embedding')",
                params![unit_row_id, input_hash],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn refresh_media_status_for_unit(&self, unit_row_id: i64) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE media_items SET
                index_status = CASE WHEN NOT EXISTS (
                    SELECT 1 FROM embedding_units required
                    WHERE required.media_row_id = media_items.row_id
                      AND required.required = 1 AND required.status != 'ready'
                ) THEN 'ready' ELSE 'partial' END,
                index_error = NULL, updated_at = ?2
             WHERE row_id = (SELECT media_row_id FROM embedding_units WHERE row_id = ?1)",
            params![unit_row_id, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn fail_embedding_batch_items(&self, job_id: Uuid, error: &str) -> Result<()> {
        let mut connection = self.database.connect()?;
        let transaction = connection.transaction()?;
        let now = Utc::now().to_rfc3339();
        transaction.execute(
            "UPDATE embedding_units SET status = 'failed', attempt_count = attempt_count + 1,
                last_error = ?2, updated_at = ?3
             WHERE row_id IN (SELECT embedding_unit_row_id FROM embedding_batch_items
                              WHERE job_id = ?1 AND embedding_unit_row_id IS NOT NULL)",
            params![job_id.to_string(), error, now],
        )?;
        transaction.execute(
            "UPDATE embedding_batch_items SET status = 'failed', last_error = ?2
             WHERE job_id = ?1 AND status = 'queued'",
            params![job_id.to_string(), error],
        )?;
        transaction.execute(
            "UPDATE media_items SET index_status = 'partial', index_error = ?2, updated_at = ?3
             WHERE row_id IN (
                SELECT units.media_row_id FROM embedding_batch_items items
                JOIN embedding_units units ON units.row_id = items.embedding_unit_row_id
                WHERE items.job_id = ?1
             )",
            params![job_id.to_string(), error, now],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn search_vectors(
        &self,
        kind: EmbeddingKind,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<RankedRow>> {
        let started = std::time::Instant::now();
        if query.len() != self.embedding_dimensions() {
            return Err(RecallError::Embedding(
                "query vector has the wrong dimensions".into(),
            ));
        }
        let table = vector_table(kind);
        let connection = self.database.connect()?;
        let dirty: bool = connection.query_row(
            "SELECT dirty FROM vector_index_state WHERE kind = ?1",
            [kind.as_str()],
            |row| row.get(0),
        )?;
        let bytes = embedding_bytes(query);
        let candidate_limit = limit.saturating_mul(VECTOR_RERANK_MULTIPLIER).max(limit);
        if dirty {
            let mut rows = exact_vector_search(&connection, table, &bytes, candidate_limit)?;
            let raw_candidates = rows.len();
            rows.truncate(limit);
            tracing::debug!(
                kind = kind.as_str(),
                backend = "exact_dirty_fallback",
                elapsed_ms = started.elapsed().as_millis(),
                requested_limit = limit,
                candidate_limit,
                raw_candidates,
                result_count = rows.len(),
                "vector search completed"
            );
            return Ok(rows);
        }

        let result = match quantized_vector_search(
            &connection,
            table,
            query,
            &bytes,
            candidate_limit,
        ) {
            Ok(mut rows) => {
                let raw_candidates = rows.len();
                rows.truncate(limit);
                (rows, "quantized", raw_candidates)
            }
            Err(error) => {
                tracing::warn!(kind = kind.as_str(), error = %error, "quantized search failed; using exact scan");
                connection.execute(
                    "UPDATE vector_index_state SET dirty = 1, updated_at = ?2 WHERE kind = ?1",
                    params![kind.as_str(), Utc::now().to_rfc3339()],
                )?;
                let mut rows = exact_vector_search(&connection, table, &bytes, candidate_limit)?;
                let raw_candidates = rows.len();
                rows.truncate(limit);
                (rows, "exact_error_fallback", raw_candidates)
            }
        };
        tracing::debug!(
            kind = kind.as_str(),
            backend = result.1,
            elapsed_ms = started.elapsed().as_millis(),
            requested_limit = limit,
            candidate_limit,
            raw_candidates = result.2,
            result_count = result.0.len(),
            "vector search completed"
        );
        Ok(result.0)
    }

    pub fn rebuild_vector_indexes(&self) -> Result<()> {
        let rebuild_started = std::time::Instant::now();
        let connection = self.database.connect()?;
        for kind in [EmbeddingKind::Content, EmbeddingKind::Metadata] {
            let table = vector_table(kind);
            let dirty: bool = connection.query_row(
                "SELECT dirty FROM vector_index_state WHERE kind = ?1",
                [kind.as_str()],
                |row| row.get(0),
            )?;
            if !dirty {
                tracing::debug!(
                    kind = kind.as_str(),
                    "vector index rebuild skipped because index is clean"
                );
                continue;
            }
            let count: i64 =
                connection.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })?;
            if count == 0 {
                tracing::debug!(
                    kind = kind.as_str(),
                    "vector index rebuild skipped because index is empty"
                );
                continue;
            }
            let kind_started = std::time::Instant::now();
            let quantized: i64 = connection.query_row(
                "SELECT vector_quantize(?1, 'embedding', 'qtype=TURBO,qbits=4')",
                [table],
                |row| row.get(0),
            )?;
            if quantized != count {
                return Err(RecallError::Internal(format!(
                    "sqlite-vector quantized {quantized} of {count} {kind:?} embeddings"
                )));
            }
            connection.query_row(
                "SELECT vector_quantize_preload(?1, 'embedding')",
                [table],
                |_| Ok(()),
            )?;
            connection.execute(
                "UPDATE vector_index_state SET dirty = 0, updated_at = ?2 WHERE kind = ?1",
                params![kind.as_str(), Utc::now().to_rfc3339()],
            )?;
            tracing::info!(
                kind = kind.as_str(),
                vector_count = count,
                elapsed_ms = kind_started.elapsed().as_millis(),
                "vector index rebuilt and preloaded"
            );
        }
        tracing::debug!(
            elapsed_ms = rebuild_started.elapsed().as_millis(),
            "vector index rebuild pass finished"
        );
        Ok(())
    }

    pub fn media_summaries_by_rows(&self, row_ids: &[i64]) -> Result<Vec<(i64, MediaSummary)>> {
        if row_ids.is_empty() {
            return Ok(Vec::new());
        }
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT row_id, id, source_id, filename, relative_path, mime_type, media_type,
                    source_format, visual_kind, frame_count, captured_at, width, height,
                    duration_seconds, title, artist, album, thumbnail_path, preview_path, embedding_mime_type,
                    embedding_transform, embedding_duration_seconds, embedding_truncated,
                    index_status, index_error, availability, missing_since, in_scope, user_note,
                    note_embedding_state
             FROM media_items WHERE row_id = ?1 AND availability = 'available' AND in_scope = 1",
        )?;
        row_ids
            .iter()
            .map(|row_id| {
                statement
                    .query_row([row_id], |row| {
                        Ok((row.get(0)?, row_to_media_summary_offset(row, 1)?))
                    })
                    .map_err(Into::into)
            })
            .collect()
    }

    pub fn counts(&self) -> Result<(u64, u64)> {
        let connection = self.database.connect()?;
        let sources = connection.query_row("SELECT COUNT(*) FROM sources", [], |row| row.get(0))?;
        let media = connection.query_row(
            "SELECT COUNT(*) FROM media_items WHERE availability = 'available' AND in_scope = 1",
            [],
            |row| row.get(0),
        )?;
        Ok((sources, media))
    }

    pub fn has_incomplete_items(&self) -> Result<bool> {
        let connection = self.database.connect()?;
        connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM media_items
                               WHERE availability = 'available' AND in_scope = 1
                                 AND index_status != 'ready')",
                [],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn begin_source_scan(&self, id: Uuid) -> Result<i64> {
        let source = self.get_source(id)?;
        if !source.root_path.is_dir() {
            let connection = self.database.connect()?;
            connection.execute(
                "UPDATE sources SET availability = 'offline',
                        last_monitor_error = 'Source folder is unavailable'
                 WHERE id = ?1",
                [id.to_string()],
            )?;
            return Err(RecallError::Filesystem(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "source folder is unavailable",
            )));
        }
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE sources SET scan_generation = scan_generation + 1,
                    availability = 'online', last_monitor_error = NULL
             WHERE id = ?1",
            [id.to_string()],
        )?;
        connection
            .query_row(
                "SELECT scan_generation FROM sources WHERE id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn finish_source_scan(
        &self,
        id: Uuid,
        generation: i64,
        complete: bool,
    ) -> Result<Vec<Uuid>> {
        let mut connection = self.database.connect()?;
        let now = Utc::now().to_rfc3339();
        let transaction = connection.transaction()?;
        let missing = if complete {
            let mut statement = transaction.prepare(
                "SELECT id FROM media_items
                 WHERE source_id = ?1 AND availability = 'available'
                   AND last_seen_generation < ?2",
            )?;
            let ids = statement
                .query_map(params![id.to_string(), generation], |row| {
                    parse_uuid(row.get::<_, String>(0)?, 0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(statement);
            transaction.execute(
                "UPDATE media_items SET availability = 'missing',
                        missing_since = COALESCE(missing_since, ?3), updated_at = ?3
                 WHERE source_id = ?1 AND availability = 'available'
                   AND last_seen_generation < ?2",
                params![id.to_string(), generation, now],
            )?;
            transaction.execute(
                "UPDATE index_failures
                    SET resolved_at = ?3, resolution = 'file_removed',
                        retry_requested_at = NULL
                  WHERE source_id = ?1 AND resolved_at IS NULL
                    AND media_id IN (
                        SELECT id FROM media_items
                         WHERE source_id = ?1 AND availability = 'missing'
                           AND last_seen_generation < ?2
                    )",
                params![id.to_string(), generation, now],
            )?;
            transaction.execute(
                "UPDATE sources SET availability = 'online', last_monitor_error = NULL,
                        last_scanned_at = ?2, last_reconciled_at = ?2 WHERE id = ?1",
                params![id.to_string(), now],
            )?;
            ids
        } else {
            transaction.execute(
                "UPDATE sources SET availability = 'degraded',
                        last_monitor_error = 'Scan was incomplete; missing files were not reconciled',
                        last_scanned_at = ?2 WHERE id = ?1",
                params![id.to_string(), now],
            )?;
            Vec::new()
        };
        transaction.commit()?;
        Ok(missing)
    }

    pub fn create_operation(&self, source_id: Uuid, kind: &str) -> Result<Operation> {
        let operation = Operation {
            id: Uuid::new_v4(),
            kind: kind.to_string(),
            source_id: Some(source_id),
            status: OperationStatus::Running,
            total_items: 0,
            completed_items: 0,
            failed_items: 0,
            current_path: None,
            started_at: Utc::now(),
            finished_at: None,
            error: None,
        };
        let connection = self.database.connect()?;
        connection.execute(
            "INSERT INTO operations(id, kind, source_id, status, started_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                operation.id.to_string(),
                operation.kind,
                source_id.to_string(),
                operation.status.as_str(),
                operation.started_at.to_rfc3339(),
            ],
        )?;
        Ok(operation)
    }

    pub fn source_has_running_operation(&self, source_id: Uuid) -> Result<bool> {
        let connection = self.database.connect()?;
        connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM operations
                               WHERE source_id = ?1 AND status = 'running')",
                [source_id.to_string()],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn set_operation_total(&self, id: Uuid, total: u64) -> Result<Operation> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE operations SET total_items = ?2 WHERE id = ?1",
            params![id.to_string(), total],
        )?;
        self.get_operation(id)
    }

    pub fn advance_operation(
        &self,
        id: Uuid,
        current_path: Option<&Path>,
        failed: bool,
    ) -> Result<Operation> {
        self.advance_operation_by(id, current_path, 1, u64::from(failed))
    }

    pub fn advance_operation_by(
        &self,
        id: Uuid,
        current_path: Option<&Path>,
        completed: u64,
        failed: u64,
    ) -> Result<Operation> {
        if failed > completed {
            return Err(RecallError::Internal(
                "failed operation increment exceeds completed increment".into(),
            ));
        }
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE operations SET completed_items = completed_items + ?2,
                    failed_items = failed_items + ?3, current_path = ?4 WHERE id = ?1",
            params![
                id.to_string(),
                completed,
                failed,
                current_path.map(|path| path.to_string_lossy()),
            ],
        )?;
        self.get_operation(id)
    }

    pub fn finish_operation(
        &self,
        id: Uuid,
        status: OperationStatus,
        error: Option<&str>,
    ) -> Result<Operation> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE operations SET status = ?2, finished_at = ?3, current_path = NULL, error = ?4 WHERE id = ?1",
            params![id.to_string(), status.as_str(), Utc::now().to_rfc3339(), error],
        )?;
        self.get_operation(id)
    }

    pub fn get_operation(&self, id: Uuid) -> Result<Operation> {
        let connection = self.database.connect()?;
        connection
            .query_row(
                "SELECT id, kind, source_id, status, total_items, completed_items, failed_items,
                        current_path, started_at, finished_at, error FROM operations WHERE id = ?1",
                [id.to_string()],
                row_to_operation,
            )
            .optional()?
            .ok_or_else(|| RecallError::NotFound(format!("operation {id}")))
    }

    pub fn list_recent_operations(&self) -> Result<Vec<Operation>> {
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT id, kind, source_id, status, total_items, completed_items, failed_items,
                    current_path, started_at, finished_at, error
             FROM operations ORDER BY started_at DESC LIMIT 30",
        )?;
        let rows = statement.query_map([], row_to_operation)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn active_operation_for_source(&self, source_id: Uuid) -> Result<Option<Operation>> {
        let connection = self.database.connect()?;
        connection
            .query_row(
                "SELECT id, kind, source_id, status, total_items, completed_items, failed_items,
                        current_path, started_at, finished_at, error
                 FROM operations WHERE source_id = ?1 AND status = 'running'",
                [source_id.to_string()],
                row_to_operation,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn begin_index_job(&self, operation_id: Uuid, source_id: Uuid) -> Result<()> {
        let mut connection = self.database.connect()?;
        let transaction = connection.transaction()?;
        let now = Utc::now().to_rfc3339();
        let priority = self.get_source(source_id)?.indexing_priority;
        transaction.execute(
            "INSERT INTO indexing_jobs(
                id, source_id, reason, priority, status, created_at, started_at
             ) VALUES (?1, ?2, 'manual', ?3, 'running', ?4, ?4)",
            params![
                operation_id.to_string(),
                source_id.to_string(),
                priority,
                now
            ],
        )?;
        for (lane, stage, status) in [
            ("local", "discovery", "active"),
            ("embedding", "provider", "queued"),
        ] {
            transaction.execute(
                "INSERT INTO indexing_work_items(
                    id, job_id, source_id, lane, stage, status, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    Uuid::new_v4().to_string(),
                    operation_id.to_string(),
                    source_id.to_string(),
                    lane,
                    stage,
                    status,
                    now
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn request_index_follow_up(&self, operation_id: Uuid) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE indexing_jobs SET follow_up_requested = 1 WHERE id = ?1",
            [operation_id.to_string()],
        )?;
        Ok(())
    }

    pub fn retire_queued_index_jobs(&self, source_id: Uuid) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE indexing_jobs SET status = 'canceled', finished_at = ?2
             WHERE source_id = ?1 AND status = 'queued'",
            params![source_id.to_string(), Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn sync_index_job(&self, operation_id: Uuid) -> Result<()> {
        let operation = self.get_operation(operation_id)?;
        let job_status = match operation.status {
            OperationStatus::Running => "running",
            OperationStatus::Completed => "completed",
            OperationStatus::Canceled => "canceled",
            OperationStatus::Failed | OperationStatus::Interrupted => "failed",
        };
        let item_status = match operation.status {
            OperationStatus::Running => "active",
            OperationStatus::Completed => "completed",
            OperationStatus::Canceled => "canceled",
            OperationStatus::Failed | OperationStatus::Interrupted => "failed",
        };
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE indexing_jobs SET status = ?2, finished_at = CASE
                    WHEN ?2 = 'running' THEN NULL ELSE ?3 END, error = ?4 WHERE id = ?1",
            params![
                operation_id.to_string(),
                job_status,
                Utc::now().to_rfc3339(),
                operation.error
            ],
        )?;
        connection.execute(
            "UPDATE indexing_work_items SET status = ?2, error = ?3, updated_at = ?4
             WHERE job_id = ?1",
            params![
                operation_id.to_string(),
                item_status,
                operation.error,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn save_media_note(&self, id: Uuid, note: &str) -> Result<MediaItem> {
        let note = note.trim();
        if note.chars().count() > 4_000 {
            return Err(RecallError::InvalidInput(
                "A media note cannot exceed 4,000 characters".into(),
            ));
        }
        let item = self.get_media(id)?;
        if item.user_note == note {
            return Ok(item);
        }
        let mut connection = self.database.connect()?;
        let transaction = connection.transaction()?;
        let now = Utc::now().to_rfc3339();
        transaction.execute(
            "UPDATE media_items SET user_note = ?2, note_revision = note_revision + 1,
                    note_updated_at = ?3, note_embedding_state = 'pending',
                    index_status = CASE WHEN index_status = 'ready' THEN 'partial' ELSE index_status END,
                    updated_at = ?3 WHERE id = ?1",
            params![id.to_string(), note, now],
        )?;
        transaction.execute(
            "UPDATE embedding_units SET status = 'pending', last_error = NULL, updated_at = ?2
             WHERE media_row_id = ?1 AND kind = 'metadata'",
            params![item.row_id, now],
        )?;
        transaction.commit()?;
        self.get_media(id)
    }

    pub fn create_folder_group(&self, name: &str) -> Result<FolderGroup> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(RecallError::InvalidInput(
                "Group names must contain 1 to 80 characters".into(),
            ));
        }
        let id = Uuid::new_v4();
        let now = Utc::now().to_rfc3339();
        let connection = self.database.connect()?;
        connection
            .execute(
                "INSERT INTO folder_groups(id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
                params![id.to_string(), name, now],
            )
            .map_err(|error| match error {
                rusqlite::Error::SqliteFailure(ref inner, _)
                    if inner.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    RecallError::InvalidInput("A group with that name already exists".into())
                }
                other => other.into(),
            })?;
        self.get_folder_group(id)
    }

    pub fn rename_folder_group(&self, id: Uuid, name: &str) -> Result<FolderGroup> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(RecallError::InvalidInput(
                "Group names must contain 1 to 80 characters".into(),
            ));
        }
        let connection = self.database.connect()?;
        let changed = connection.execute(
            "UPDATE folder_groups SET name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id.to_string(), name, Utc::now().to_rfc3339()],
        )?;
        if changed == 0 {
            return Err(RecallError::NotFound(format!("folder group {id}")));
        }
        self.get_folder_group(id)
    }

    pub fn replace_folder_group_folders(
        &self,
        id: Uuid,
        folders: &[FolderReference],
    ) -> Result<FolderGroup> {
        self.get_folder_group(id)?;
        let mut normalized = Vec::with_capacity(folders.len());
        for folder in folders {
            let source = self.get_source(folder.source_id)?;
            normalized.push((
                folder.source_id,
                normalize_relative_folder(&source.root_path, &folder.relative_folder)?,
            ));
        }
        let mut connection = self.database.connect()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "DELETE FROM folder_group_folders WHERE group_id = ?1",
            [id.to_string()],
        )?;
        for (source_id, folder) in normalized {
            transaction.execute(
                "INSERT OR IGNORE INTO folder_group_folders(group_id, source_id, relative_folder)
                 VALUES (?1, ?2, ?3)",
                params![
                    id.to_string(),
                    source_id.to_string(),
                    folder.to_string_lossy()
                ],
            )?;
        }
        transaction.execute(
            "UPDATE folder_groups SET updated_at = ?2 WHERE id = ?1",
            params![id.to_string(), Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
        self.get_folder_group(id)
    }

    pub fn delete_folder_group(&self, id: Uuid) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute("DELETE FROM folder_groups WHERE id = ?1", [id.to_string()])?;
        Ok(())
    }

    pub fn list_folder_groups(&self) -> Result<Vec<FolderGroup>> {
        let connection = self.database.connect()?;
        let mut statement =
            connection.prepare("SELECT id FROM folder_groups ORDER BY name COLLATE NOCASE")?;
        let ids = statement
            .query_map([], |row| parse_uuid(row.get(0)?, 0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.into_iter()
            .map(|id| self.get_folder_group(id))
            .collect()
    }

    pub fn get_folder_group(&self, id: Uuid) -> Result<FolderGroup> {
        let connection = self.database.connect()?;
        let (name, created_at, updated_at): (String, String, String) = connection
            .query_row(
                "SELECT name, created_at, updated_at FROM folder_groups WHERE id = ?1",
                [id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| RecallError::NotFound(format!("folder group {id}")))?;
        let mut statement = connection.prepare(
            "SELECT source_id, relative_folder FROM folder_group_folders
             WHERE group_id = ?1 ORDER BY source_id, relative_folder",
        )?;
        let folders = statement
            .query_map([id.to_string()], |row| {
                Ok(FolderReference {
                    source_id: parse_uuid(row.get(0)?, 0)?,
                    relative_folder: PathBuf::from(row.get::<_, String>(1)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(FolderGroup {
            id,
            name,
            folders,
            created_at: parse_utc(created_at, 1)?,
            updated_at: parse_utc(updated_at, 2)?,
        })
    }

    pub fn media_matches_group(&self, media_id: Uuid, group_id: Uuid) -> Result<bool> {
        let item = self.get_media(media_id)?;
        Ok(self
            .get_folder_group(group_id)?
            .folders
            .iter()
            .any(|folder| {
                folder.source_id == item.source_id
                    && path_is_within(&item.relative_path, &folder.relative_folder)
            }))
    }

    pub fn list_source_rules(&self, source_id: Uuid) -> Result<Vec<SourceIndexRule>> {
        self.get_source(source_id)?;
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT id, relative_folder, action FROM source_index_rules
             WHERE source_id = ?1 ORDER BY length(relative_folder), relative_folder",
        )?;
        let rules = statement
            .query_map([source_id.to_string()], |row| {
                let action = match row.get::<_, String>(2)?.as_str() {
                    "include" => SourceRuleAction::Include,
                    "exclude" => SourceRuleAction::Exclude,
                    value => {
                        return Err(conversion_error(
                            2,
                            Type::Text,
                            std::io::Error::other(format!("unknown source rule action: {value}")),
                        ))
                    }
                };
                Ok(SourceIndexRule {
                    id: parse_uuid(row.get(0)?, 0)?,
                    source_id,
                    relative_folder: PathBuf::from(row.get::<_, String>(1)?),
                    action,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(RecallError::from)?;
        Ok(rules)
    }

    pub fn preview_source_rules(
        &self,
        source_id: Uuid,
        rules: &[(PathBuf, SourceRuleAction)],
    ) -> Result<RulePreview> {
        let source = self.get_source(source_id)?;
        let normalized = normalize_rules(&source.root_path, rules)?;
        let connection = self.database.connect()?;
        let mut statement = connection
            .prepare("SELECT relative_path, in_scope FROM media_items WHERE source_id = ?1")?;
        let rows = statement
            .query_map([source_id.to_string()], |row| {
                Ok((
                    PathBuf::from(row.get::<_, String>(0)?),
                    row.get::<_, bool>(1)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let affected = rows
            .iter()
            .filter(|(path, current)| rule_includes(path, &normalized) != *current)
            .count() as u64;
        let supported = walkdir::WalkDir::new(&source.root_path)
            .follow_links(false)
            .into_iter()
            .filter_map(std::result::Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .filter_map(|entry| {
                entry
                    .path()
                    .strip_prefix(&source.root_path)
                    .ok()
                    .map(PathBuf::from)
            })
            .filter(|path| rule_includes(path, &normalized))
            .filter(|path| {
                path.extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(is_known_media_extension)
            })
            .count() as u64;
        Ok(RulePreview {
            source_id,
            supported_media_count: supported,
            indexed_items_affected: affected,
        })
    }

    pub fn apply_source_rules(
        &self,
        source_id: Uuid,
        rules: &[(PathBuf, SourceRuleAction)],
    ) -> Result<Vec<SourceIndexRule>> {
        let source = self.get_source(source_id)?;
        let normalized = normalize_rules(&source.root_path, rules)?;
        let mut connection = self.database.connect()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "DELETE FROM source_index_rules WHERE source_id = ?1",
            [source_id.to_string()],
        )?;
        let now = Utc::now().to_rfc3339();
        for (folder, action) in &normalized {
            transaction.execute(
                "INSERT INTO source_index_rules(id, source_id, relative_folder, action, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![
                    Uuid::new_v4().to_string(),
                    source_id.to_string(),
                    folder.to_string_lossy(),
                    action.as_str(),
                    now
                ],
            )?;
        }
        let mut statement = transaction
            .prepare("SELECT row_id, relative_path FROM media_items WHERE source_id = ?1")?;
        let media = statement
            .query_map([source_id.to_string()], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    PathBuf::from(row.get::<_, String>(1)?),
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(statement);
        for (row_id, path) in media {
            transaction.execute(
                "UPDATE media_items SET in_scope = ?2, updated_at = ?3 WHERE row_id = ?1",
                params![row_id, rule_includes(&path, &normalized), now],
            )?;
        }
        transaction.execute(
            "UPDATE index_failures
                SET resolved_at = ?2, resolution = 'excluded',
                    retry_requested_at = NULL
              WHERE source_id = ?1 AND resolved_at IS NULL
                AND media_id IN (
                    SELECT id FROM media_items
                     WHERE source_id = ?1 AND in_scope = 0
                )",
            params![source_id.to_string(), now],
        )?;
        transaction.commit()?;
        self.list_source_rules(source_id)
    }

    pub fn path_in_scope(&self, source_id: Uuid, path: &Path) -> Result<bool> {
        let rules = self
            .list_source_rules(source_id)?
            .into_iter()
            .map(|rule| (rule.relative_folder, rule.action))
            .collect::<Vec<_>>();
        Ok(rule_includes(path, &rules))
    }

    pub fn mark_excluded_seen(
        &self,
        source_id: Uuid,
        path: &Path,
        scan_generation: i64,
    ) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE media_items SET last_seen_generation = ?3, in_scope = 0, updated_at = ?4
             WHERE source_id = ?1 AND relative_path = ?2",
            params![
                source_id.to_string(),
                path.to_string_lossy(),
                scan_generation,
                Utc::now().to_rfc3339()
            ],
        )?;
        connection.execute(
            "UPDATE index_failures
                SET resolved_at = ?3, resolution = 'excluded',
                    retry_requested_at = NULL
              WHERE source_id = ?1 AND relative_path = ?2
                AND resolved_at IS NULL",
            params![
                source_id.to_string(),
                path.to_string_lossy(),
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn set_lane_paused(&self, lane: &str, paused: bool) -> Result<QueueSnapshot> {
        let key = match lane {
            "local" => "local_lane_paused",
            "embedding" => "embedding_lane_paused",
            _ => return Err(RecallError::InvalidInput("Unknown indexing lane".into())),
        };
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE app_settings SET value = ?2, updated_at = ?3 WHERE key = ?1",
            params![key, paused.to_string(), Utc::now().to_rfc3339()],
        )?;
        self.queue_snapshot()
    }

    pub fn lane_paused(&self, lane: &str) -> Result<bool> {
        let key = match lane {
            "local" => "local_lane_paused",
            "embedding" => "embedding_lane_paused",
            _ => return Err(RecallError::InvalidInput("Unknown indexing lane".into())),
        };
        let connection = self.database.connect()?;
        connection
            .query_row(
                "SELECT value = 'true' FROM app_settings WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn set_source_paused(&self, id: Uuid, paused: bool) -> Result<Source> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE sources SET indexing_paused = ?2 WHERE id = ?1",
            params![id.to_string(), paused],
        )?;
        self.get_source(id)
    }

    pub fn reprioritize_source(&self, id: Uuid, priority: i32) -> Result<Source> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE sources SET indexing_priority = ?2 WHERE id = ?1",
            params![id.to_string(), priority],
        )?;
        self.get_source(id)
    }

    pub fn set_source_watch_active(&self, id: Uuid, active: bool) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE sources SET watch_active = ?2,
                    last_monitor_error = CASE WHEN ?2 THEN NULL ELSE last_monitor_error END
             WHERE id = ?1",
            params![id.to_string(), active],
        )?;
        Ok(())
    }

    pub fn relocate_source(&self, id: Uuid, new_root: &Path) -> Result<Source> {
        if !new_root.is_dir() {
            return Err(RecallError::InvalidInput(
                "The selected source must be an existing directory".into(),
            ));
        }
        let root = new_root.canonicalize()?;
        let connection = self.database.connect()?;
        connection
            .execute(
                "UPDATE sources SET root_path = ?2, name = ?3, availability = 'online',
                        watch_active = 0, last_monitor_error = NULL WHERE id = ?1",
                params![
                    id.to_string(),
                    root.to_string_lossy(),
                    root.file_name()
                        .and_then(|value| value.to_str())
                        .unwrap_or("Media")
                ],
            )
            .map_err(|error| match error {
                rusqlite::Error::SqliteFailure(ref inner, _)
                    if inner.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    RecallError::InvalidInput("That source folder is already registered".into())
                }
                other => other.into(),
            })?;
        self.get_source(id)
    }

    pub fn queue_snapshot(&self) -> Result<QueueSnapshot> {
        let connection = self.database.connect()?;
        let paused = |key: &str| -> Result<bool> {
            Ok(connection.query_row(
                "SELECT value = 'true' FROM app_settings WHERE key = ?1",
                [key],
                |row| row.get(0),
            )?)
        };
        let lane = |name: &str, is_paused: bool| -> Result<QueueLaneSnapshot> {
            let count = |status: &str| -> Result<u64> {
                Ok(connection.query_row(
                    "SELECT COUNT(*) FROM indexing_work_items WHERE lane = ?1 AND status = ?2",
                    params![name, status],
                    |row| row.get(0),
                )?)
            };
            Ok(QueueLaneSnapshot {
                paused: is_paused,
                queued: count("queued")?,
                active: count("active")?,
                completed: count("completed")?,
                skipped: count("skipped")?,
                failed: count("failed")?,
            })
        };
        Ok(QueueSnapshot {
            local: lane("local", paused("local_lane_paused")?)?,
            embedding: lane("embedding", paused("embedding_lane_paused")?)?,
            sources: self.list_sources()?,
            active_issue_count: connection.query_row(
                "SELECT COUNT(*) FROM index_failures WHERE resolved_at IS NULL",
                [],
                |row| row.get(0),
            )?,
        })
    }

    pub fn list_index_failures(
        &self,
        source_id: Option<Uuid>,
        group_id: Option<Uuid>,
        category: Option<&str>,
        stage: Option<&str>,
        include_resolved: bool,
    ) -> Result<Vec<IndexFailure>> {
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT failures.id, failures.source_id, sources.name, failures.media_id,
                    failures.relative_path, failures.stage, failures.category,
                    failures.diagnostic_code, failures.retryable, failures.occurrence_count,
                    failures.first_seen_at, failures.last_seen_at, failures.file_size,
                    failures.resolved_at, failures.resolution, failures.error
             FROM index_failures failures
             JOIN sources ON sources.id = failures.source_id
             WHERE (?1 IS NULL OR failures.source_id = ?1)
               AND (?2 IS NULL OR failures.category = ?2)
               AND (?3 IS NULL OR failures.stage = ?3)
               AND (?4 OR failures.resolved_at IS NULL)
             ORDER BY failures.resolved_at IS NOT NULL, failures.last_seen_at DESC",
        )?;
        let failures = statement
            .query_map(
                params![
                    source_id.map(|id| id.to_string()),
                    category,
                    stage,
                    include_resolved
                ],
                |row| {
                    Ok(IndexFailure {
                        id: parse_uuid(row.get(0)?, 0)?,
                        source_id: parse_uuid(row.get(1)?, 1)?,
                        source_name: row.get(2)?,
                        media_id: row
                            .get::<_, Option<String>>(3)?
                            .map(|value| parse_uuid(value, 3))
                            .transpose()?,
                        relative_path: row.get::<_, Option<String>>(4)?.map(PathBuf::from),
                        stage: row.get(5)?,
                        category: row.get(6)?,
                        diagnostic_code: row.get(7)?,
                        retryable: row.get(8)?,
                        occurrence_count: row.get(9)?,
                        first_seen_at: parse_utc(row.get(10)?, 10)?,
                        last_seen_at: parse_utc(row.get(11)?, 11)?,
                        file_size: row.get(12)?,
                        resolved_at: row
                            .get::<_, Option<String>>(13)?
                            .map(|value| parse_utc(value, 13))
                            .transpose()?,
                        resolution: row.get(14)?,
                        error: row.get(15)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(RecallError::from)?;
        if let Some(group_id) = group_id {
            Ok(failures
                .into_iter()
                .filter(|failure| {
                    failure.media_id.is_some_and(|media_id| {
                        self.media_matches_group(media_id, group_id)
                            .unwrap_or(false)
                    })
                })
                .collect::<Vec<_>>())
        } else {
            Ok(failures)
        }
    }

    pub fn record_index_failure(
        &self,
        source_id: Uuid,
        media_id: Option<Uuid>,
        relative_path: Option<&Path>,
        stage: &str,
        category: &str,
        diagnostic_code: &str,
        retryable: bool,
        error: &str,
    ) -> Result<()> {
        let connection = self.database.connect()?;
        let media = media_id.map(|id| id.to_string());
        let path = relative_path.map(|path| path.to_string_lossy().into_owned());
        let fingerprint: Option<(u64, String, String)> = media_id
            .map(|id| {
                connection
                    .query_row(
                        "SELECT file_size, modified_at, content_hash
                         FROM media_items WHERE id = ?1",
                        [id.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()
            })
            .transpose()?
            .flatten();
        let existing: Option<String> = connection
            .query_row(
                "SELECT id FROM index_failures WHERE source_id = ?1
                 AND IFNULL(media_id, '') = IFNULL(?2, '')
                 AND IFNULL(relative_path, '') = IFNULL(?3, '')
                 AND stage = ?4 AND resolved_at IS NULL",
                params![source_id.to_string(), media, path, stage],
                |row| row.get(0),
            )
            .optional()?;
        let now = Utc::now().to_rfc3339();
        if let Some(id) = existing {
            connection.execute(
                "UPDATE index_failures SET occurrence_count = occurrence_count + 1,
                        category = ?2, diagnostic_code = ?3, retryable = ?4,
                        last_seen_at = ?5, error = ?6, file_size = ?7,
                        modified_at = ?8, content_hash = ?9, retry_requested_at = NULL
                  WHERE id = ?1",
                params![
                    id,
                    category,
                    diagnostic_code,
                    retryable,
                    now,
                    error,
                    fingerprint.as_ref().map(|value| value.0),
                    fingerprint.as_ref().map(|value| value.1.as_str()),
                    fingerprint.as_ref().map(|value| value.2.as_str())
                ],
            )?;
        } else {
            connection.execute(
                "INSERT INTO index_failures(
                    id, source_id, media_id, relative_path, stage, category, retryable,
                    first_seen_at, last_seen_at, error, diagnostic_code, file_size,
                    modified_at, content_hash
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    Uuid::new_v4().to_string(),
                    source_id.to_string(),
                    media,
                    path,
                    stage,
                    category,
                    retryable,
                    now,
                    error,
                    diagnostic_code,
                    fingerprint.as_ref().map(|value| value.0),
                    fingerprint.as_ref().map(|value| value.1.as_str()),
                    fingerprint.as_ref().map(|value| value.2.as_str())
                ],
            )?;
        }
        Ok(())
    }

    pub fn terminal_failure_paths(&self, source_id: Uuid) -> Result<HashSet<PathBuf>> {
        let connection = self.database.connect()?;
        let mut statement = connection.prepare(
            "SELECT failures.relative_path
             FROM index_failures failures
             JOIN media_items media ON media.id = failures.media_id
             WHERE failures.source_id = ?1
               AND failures.resolved_at IS NULL
               AND failures.retryable = 0
               AND failures.retry_requested_at IS NULL
               AND failures.file_size = media.file_size
               AND failures.modified_at = media.modified_at
               AND failures.content_hash = media.content_hash",
        )?;
        let paths = statement
            .query_map([source_id.to_string()], |row| {
                Ok(PathBuf::from(row.get::<_, String>(0)?))
            })?
            .collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(RecallError::from)?;
        Ok(paths)
    }

    pub fn resolve_failures_for_media(
        &self,
        media_id: Uuid,
        stage: Option<&str>,
        resolution: &str,
    ) -> Result<()> {
        let connection = self.database.connect()?;
        connection.execute(
            "UPDATE index_failures
                SET resolved_at = ?2, resolution = ?3, retry_requested_at = NULL
              WHERE media_id = ?1 AND resolved_at IS NULL
                AND (?4 IS NULL OR stage = ?4)",
            params![
                media_id.to_string(),
                Utc::now().to_rfc3339(),
                resolution,
                stage
            ],
        )?;
        Ok(())
    }

    pub fn request_failure_retries(&self, failure_ids: &[Uuid]) -> Result<Vec<Uuid>> {
        if failure_ids.is_empty() || failure_ids.len() > 500 {
            return Err(RecallError::InvalidInput(
                "select between 1 and 500 active issues to retry".into(),
            ));
        }
        let mut connection = self.database.connect()?;
        let transaction = connection.transaction()?;
        let now = Utc::now().to_rfc3339();
        let mut sources = HashSet::new();
        for failure_id in failure_ids {
            let source: Option<String> = transaction
                .query_row(
                    "SELECT source_id FROM index_failures
                     WHERE id = ?1 AND resolved_at IS NULL",
                    [failure_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let source = source.ok_or_else(|| {
                RecallError::NotFound(format!("active index failure {failure_id}"))
            })?;
            transaction.execute(
                "UPDATE index_failures SET retry_requested_at = ?2 WHERE id = ?1",
                params![failure_id.to_string(), now],
            )?;
            sources.insert(
                Uuid::parse_str(&source)
                    .map_err(|error| RecallError::Internal(error.to_string()))?,
            );
        }
        transaction.commit()?;
        let mut sources = sources.into_iter().collect::<Vec<_>>();
        sources.sort_unstable();
        Ok(sources)
    }
}

fn usage_totals(connection: &rusqlite::Connection, predicate: &str) -> Result<ApiUsageTotals> {
    let query = format!(
        "SELECT
            COALESCE(SUM(request_count), 0),
            COALESCE(SUM(text_tokens + image_tokens + audio_tokens + video_tokens + other_tokens), 0),
            COALESCE(SUM(
                (text_tokens + other_tokens) * 0.20 / 1000000.0 +
                image_tokens * 0.45 / 1000000.0 +
                audio_tokens * 6.50 / 1000000.0 +
                video_tokens * 12.00 / 1000000.0
            ) FILTER (WHERE billing_mode = 'standard'), 0.0) +
            COALESCE(SUM(
                (text_tokens + other_tokens) * 0.10 / 1000000.0 +
                image_tokens * 0.225 / 1000000.0 +
                audio_tokens * 3.25 / 1000000.0 +
                video_tokens * 6.00 / 1000000.0
            ) FILTER (WHERE billing_mode = 'batch'), 0.0)
         FROM api_usage_events WHERE {predicate}"
    );
    connection
        .query_row(&query, [], |row| {
            Ok(ApiUsageTotals {
                request_count: row.get::<_, i64>(0)? as u64,
                token_count: row.get::<_, i64>(1)? as u64,
                estimated_cost_usd: row.get(2)?,
            })
        })
        .map_err(Into::into)
}

fn checked_source_path(root: &Path, relative: &Path) -> Result<PathBuf> {
    if relative.is_absolute()
        || relative
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(RecallError::InvalidInput(
            "Media path escapes its registered source".into(),
        ));
    }
    let canonical_root = root.canonicalize()?;
    let candidate = canonical_root.join(relative).canonicalize()?;
    if !candidate.starts_with(&canonical_root) {
        return Err(RecallError::InvalidInput(
            "Media path escapes its registered source".into(),
        ));
    }
    Ok(candidate)
}

fn normalize_relative_folder(root: &Path, relative: &Path) -> Result<PathBuf> {
    if relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(RecallError::InvalidInput(
            "Folder references must remain inside their source".into(),
        ));
    }
    let normalized = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value),
            _ => None,
        })
        .collect::<PathBuf>();
    let canonical_root = root.canonicalize()?;
    let candidate = canonical_root.join(&normalized);
    if candidate.exists() {
        let canonical = candidate.canonicalize()?;
        if !canonical.starts_with(&canonical_root) {
            return Err(RecallError::InvalidInput(
                "Folder references cannot traverse a symlink outside their source".into(),
            ));
        }
    }
    Ok(normalized)
}

fn normalize_rules(
    root: &Path,
    rules: &[(PathBuf, SourceRuleAction)],
) -> Result<Vec<(PathBuf, SourceRuleAction)>> {
    rules
        .iter()
        .map(|(folder, action)| Ok((normalize_relative_folder(root, folder)?, *action)))
        .collect()
}

fn path_is_within(path: &Path, folder: &Path) -> bool {
    let path = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let folder = folder
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    if folder.len() > path.len() {
        return false;
    }
    path.iter().zip(folder.iter()).all(|(left, right)| {
        if cfg!(target_os = "windows") {
            left.eq_ignore_ascii_case(right)
        } else {
            left == right
        }
    })
}

fn rule_includes(path: &Path, rules: &[(PathBuf, SourceRuleAction)]) -> bool {
    rules
        .iter()
        .filter(|(folder, _)| path_is_within(path, folder))
        .max_by(|(left_folder, left_action), (right_folder, right_action)| {
            left_folder
                .components()
                .count()
                .cmp(&right_folder.components().count())
                .then_with(|| {
                    matches!(left_action, SourceRuleAction::Exclude)
                        .cmp(&matches!(right_action, SourceRuleAction::Exclude))
                })
        })
        .map_or(true, |(_, action)| {
            matches!(action, SourceRuleAction::Include)
        })
}

fn is_known_media_extension(extension: &str) -> bool {
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "webp"
            | "bmp"
            | "tif"
            | "tiff"
            | "heic"
            | "heif"
            | "avif"
            | "mp4"
            | "mov"
            | "mkv"
            | "webm"
            | "avi"
            | "m4v"
            | "mp3"
            | "wav"
            | "flac"
            | "m4a"
            | "aac"
            | "ogg"
            | "opus"
            | "aiff"
            | "alac"
            | "wma"
            | "amr"
    )
}

fn embedding_bytes(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn vector_table(kind: EmbeddingKind) -> &'static str {
    match kind {
        EmbeddingKind::Content => "content_vectors",
        EmbeddingKind::Metadata => "metadata_vectors",
    }
}

fn exact_vector_search(
    connection: &rusqlite::Connection,
    table: &str,
    query: &[u8],
    limit: usize,
) -> Result<Vec<RankedRow>> {
    let sql = format!(
        "SELECT units.media_row_id, units.id, units.representation, units.start_ms, units.end_ms, candidate.distance
         FROM vector_full_scan('{table}', 'embedding', ?1, ?2) candidate
         JOIN embeddings ON embeddings.row_id = candidate.rowid
         JOIN embedding_units units ON units.row_id = embeddings.unit_row_id
         JOIN media_items media ON media.row_id = units.media_row_id AND media.availability = 'available'
         ORDER BY candidate.distance, candidate.rowid"
    );
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(params![query, limit as i64], |row| {
        Ok(RankedRow {
            media_row_id: row.get(0)?,
            embedding_unit_id: parse_uuid(row.get::<_, String>(1)?, 1)?,
            representation: row.get(2)?,
            start_ms: row.get::<_, Option<i64>>(3)?.map(|value| value as u64),
            end_ms: row.get::<_, Option<i64>>(4)?.map(|value| value as u64),
            _distance: row.get(5)?,
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

fn quantized_vector_search(
    connection: &rusqlite::Connection,
    table: &str,
    query: &[f32],
    query_bytes: &[u8],
    limit: usize,
) -> Result<Vec<RankedRow>> {
    let candidates = limit.saturating_mul(VECTOR_RERANK_MULTIPLIER).max(limit);
    let sql = format!(
        "SELECT units.media_row_id, units.id, units.representation, units.start_ms, units.end_ms, source.embedding \
         FROM vector_quantize_scan('{table}', 'embedding', ?1, ?2) AS candidate \
         JOIN {table} AS source ON source.rowid = candidate.rowid \
         JOIN embeddings ON embeddings.row_id = source.embedding_row_id \
         JOIN embedding_units units ON units.row_id = embeddings.unit_row_id \
         JOIN media_items media ON media.row_id = units.media_row_id AND media.availability = 'available'"
    );
    let mut statement = connection.prepare(&sql)?;
    let rows = statement
        .query_map(params![query_bytes, candidates as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                parse_uuid(row.get::<_, String>(1)?, 1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Vec<u8>>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut ranked = rows
        .into_iter()
        .map(
            |(media_row_id, embedding_unit_id, representation, start_ms, end_ms, embedding)| {
                Ok(RankedRow {
                    media_row_id,
                    embedding_unit_id,
                    representation,
                    start_ms: start_ms.map(|value| value as u64),
                    end_ms: end_ms.map(|value| value as u64),
                    _distance: cosine_distance(query, &embedding)?,
                })
            },
        )
        .collect::<Result<Vec<_>>>()?;
    ranked.sort_unstable_by(|left, right| {
        left._distance
            .total_cmp(&right._distance)
            .then_with(|| left.media_row_id.cmp(&right.media_row_id))
            .then_with(|| left.embedding_unit_id.cmp(&right.embedding_unit_id))
    });
    ranked.truncate(limit);
    Ok(ranked)
}

fn cosine_distance(query: &[f32], embedding: &[u8]) -> Result<f32> {
    if embedding.len() != std::mem::size_of_val(query) {
        return Err(RecallError::Embedding(format!(
            "stored vector has {} bytes; expected {}",
            embedding.len(),
            std::mem::size_of_val(query)
        )));
    }
    let mut dot = 0.0_f32;
    let mut query_norm = 0.0_f32;
    let mut embedding_norm = 0.0_f32;
    for (query, bytes) in query.iter().zip(embedding.chunks_exact(4)) {
        let stored = f32::from_le_bytes(bytes.try_into().expect("four-byte chunk"));
        dot += query * stored;
        query_norm += query * query;
        embedding_norm += stored * stored;
    }
    let denominator = query_norm.sqrt() * embedding_norm.sqrt();
    Ok(if denominator == 0.0 {
        1.0
    } else {
        1.0 - dot / denominator
    })
}

fn row_to_source(row: &Row<'_>) -> rusqlite::Result<Source> {
    Ok(Source {
        id: parse_uuid(row.get::<_, String>(0)?, 0)?,
        name: row.get(1)?,
        root_path: PathBuf::from(row.get::<_, String>(2)?),
        created_at: parse_utc(row.get::<_, String>(3)?, 3)?,
        last_scanned_at: row
            .get::<_, Option<String>>(4)?
            .map(|value| parse_utc(value, 4))
            .transpose()?,
        availability: parse_source_availability(row.get::<_, String>(5)?, 5)?,
        last_reconciled_at: row
            .get::<_, Option<String>>(6)?
            .map(|value| parse_utc(value, 6))
            .transpose()?,
        last_monitor_error: row.get(7)?,
        watch_active: row.get(8)?,
        indexing_paused: row.get(9)?,
        indexing_priority: row.get(10)?,
    })
}

fn row_to_media_summary(row: &Row<'_>) -> rusqlite::Result<MediaSummary> {
    row_to_media_summary_offset(row, 0)
}

fn row_to_media_summary_offset(row: &Row<'_>, offset: usize) -> rusqlite::Result<MediaSummary> {
    let media_type = parse_media_type(row.get::<_, String>(offset + 5)?, offset + 5)?;
    let visual_kind = parse_visual_kind(row.get::<_, String>(offset + 7)?, offset + 7)?;
    let embedding_transform =
        parse_embedding_transform(row.get::<_, String>(offset + 19)?, offset + 19)?;
    let status = parse_index_status(row.get::<_, String>(offset + 22)?, offset + 22)?;
    Ok(MediaSummary {
        id: parse_uuid(row.get::<_, String>(offset)?, offset)?,
        source_id: parse_uuid(row.get::<_, String>(offset + 1)?, offset + 1)?,
        filename: row.get(offset + 2)?,
        relative_path: PathBuf::from(row.get::<_, String>(offset + 3)?),
        mime_type: row.get(offset + 4)?,
        media_type,
        source_format: row.get(offset + 6)?,
        visual_kind,
        frame_count: row.get(offset + 8)?,
        captured_at: row
            .get::<_, Option<String>>(offset + 9)?
            .map(|value| parse_fixed(value, offset + 9))
            .transpose()?,
        width: row.get(offset + 10)?,
        height: row.get(offset + 11)?,
        duration_seconds: row.get(offset + 12)?,
        title: row.get(offset + 13)?,
        artist: row.get(offset + 14)?,
        album: row.get(offset + 15)?,
        thumbnail_url: row.get(offset + 16)?,
        preview_url: row.get(offset + 17)?,
        embedding_mime_type: row.get(offset + 18)?,
        embedding_transform,
        embedding_duration_seconds: row.get(offset + 20)?,
        embedding_truncated: row.get(offset + 21)?,
        index_status: status,
        index_error: row.get(offset + 23)?,
        availability: parse_media_availability(row.get::<_, String>(offset + 24)?, offset + 24)?,
        missing_since: row
            .get::<_, Option<String>>(offset + 25)?
            .map(|value| parse_utc(value, offset + 25))
            .transpose()?,
        in_scope: row.get(offset + 26)?,
        user_note: row.get(offset + 27)?,
        note_embedding_state: parse_note_embedding_state(
            row.get::<_, String>(offset + 28)?,
            offset + 28,
        )?,
    })
}

fn row_to_media_item(row: &Row<'_>) -> rusqlite::Result<MediaItem> {
    Ok(MediaItem {
        row_id: row.get(0)?,
        id: parse_uuid(row.get::<_, String>(1)?, 1)?,
        source_id: parse_uuid(row.get::<_, String>(2)?, 2)?,
        relative_path: PathBuf::from(row.get::<_, String>(3)?),
        filename: row.get(4)?,
        mime_type: row.get(5)?,
        media_type: parse_media_type(row.get::<_, String>(6)?, 6)?,
        source_format: row.get(7)?,
        visual_kind: parse_visual_kind(row.get::<_, String>(8)?, 8)?,
        frame_count: row.get(9)?,
        file_size: row.get(10)?,
        modified_at: parse_utc(row.get::<_, String>(11)?, 11)?,
        content_hash: row.get(12)?,
        captured_at: row
            .get::<_, Option<String>>(13)?
            .map(|value| parse_fixed(value, 13))
            .transpose()?,
        width: row.get(14)?,
        height: row.get(15)?,
        duration_seconds: row.get(16)?,
        camera: row.get(17)?,
        latitude: row.get(18)?,
        longitude: row.get(19)?,
        title: row.get(20)?,
        artist: row.get(21)?,
        album: row.get(22)?,
        album_artist: row.get(23)?,
        genre: row.get(24)?,
        track_number: row.get(25)?,
        disc_number: row.get(26)?,
        year: row.get(27)?,
        audio_codec: row.get(28)?,
        sample_rate: row.get(29)?,
        channel_count: row.get(30)?,
        bit_rate: row.get(31)?,
        thumbnail_path: row.get::<_, Option<String>>(32)?.map(PathBuf::from),
        preview_path: row.get::<_, Option<String>>(33)?.map(PathBuf::from),
        embedding_mime_type: row.get(34)?,
        embedding_transform: parse_embedding_transform(row.get::<_, String>(35)?, 35)?,
        embedding_duration_seconds: row.get(36)?,
        embedding_truncated: row.get(37)?,
        index_status: parse_index_status(row.get::<_, String>(38)?, 38)?,
        index_error: row.get(39)?,
        availability: parse_media_availability(row.get::<_, String>(40)?, 40)?,
        missing_since: row
            .get::<_, Option<String>>(41)?
            .map(|value| parse_utc(value, 41))
            .transpose()?,
        content_revision: row.get(42)?,
        in_scope: row.get(43)?,
        user_note: row.get(44)?,
        note_revision: row.get(45)?,
        note_updated_at: row
            .get::<_, Option<String>>(46)?
            .map(|value| parse_utc(value, 46))
            .transpose()?,
        note_embedding_state: parse_note_embedding_state(row.get::<_, String>(47)?, 47)?,
    })
}

const EMBEDDING_BATCH_SELECT_BY_ID: &str =
    "SELECT id, provider_job_name, display_name, mode, state, model, dimensions,
            prompt_version, strategy_version, request_count, request_fingerprint,
            input_file_name, output_file_name, last_error
     FROM embedding_batch_jobs WHERE id = ?1";

const EMBEDDING_BATCH_SELECT_BY_FINGERPRINT: &str =
    "SELECT id, provider_job_name, display_name, mode, state, model, dimensions,
            prompt_version, strategy_version, request_count, request_fingerprint,
            input_file_name, output_file_name, last_error
     FROM embedding_batch_jobs WHERE request_fingerprint = ?1";

fn row_to_embedding_batch_job(row: &Row<'_>) -> rusqlite::Result<EmbeddingBatchJob> {
    let mode = EmbeddingBatchMode::from_str(&row.get::<_, String>(3)?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(3, Type::Text, Box::new(error))
    })?;
    let state = EmbeddingBatchState::from_str(&row.get::<_, String>(4)?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(error))
    })?;
    Ok(EmbeddingBatchJob {
        id: parse_uuid(row.get(0)?, 0)?,
        provider_job_name: row.get(1)?,
        display_name: row.get(2)?,
        mode,
        state,
        model: row.get(5)?,
        dimensions: row.get::<_, i64>(6)? as usize,
        prompt_version: row.get::<_, i64>(7)? as u32,
        strategy_version: row.get::<_, i64>(8)? as u32,
        request_count: row.get::<_, i64>(9)? as usize,
        request_fingerprint: row.get(10)?,
        input_file_name: row.get(11)?,
        output_file_name: row.get(12)?,
        last_error: row.get(13)?,
    })
}

fn row_to_operation(row: &Row<'_>) -> rusqlite::Result<Operation> {
    let source_id = row
        .get::<_, Option<String>>(2)?
        .map(|value| parse_uuid(value, 2))
        .transpose()?;
    let status_value: String = row.get(3)?;
    let status = OperationStatus::try_from(status_value.as_str())
        .map_err(|error| conversion_error(3, Type::Text, std::io::Error::other(error)))?;
    Ok(Operation {
        id: parse_uuid(row.get(0)?, 0)?,
        kind: row.get(1)?,
        source_id,
        status,
        total_items: row.get(4)?,
        completed_items: row.get(5)?,
        failed_items: row.get(6)?,
        current_path: row.get::<_, Option<String>>(7)?.map(PathBuf::from),
        started_at: parse_utc(row.get(8)?, 8)?,
        finished_at: row
            .get::<_, Option<String>>(9)?
            .map(|value| parse_utc(value, 9))
            .transpose()?,
        error: row.get(10)?,
    })
}

fn parse_uuid(value: String, column: usize) -> rusqlite::Result<Uuid> {
    Uuid::from_str(&value).map_err(|error| conversion_error(column, Type::Text, error))
}

fn parse_utc(value: String, column: usize) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&value)
        .map(|date| date.with_timezone(&Utc))
        .map_err(|error| conversion_error(column, Type::Text, error))
}

fn parse_fixed(value: String, column: usize) -> rusqlite::Result<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(&value)
        .map_err(|error| conversion_error(column, Type::Text, error))
}

fn parse_media_type(value: String, column: usize) -> rusqlite::Result<MediaType> {
    MediaType::try_from(value.as_str())
        .map_err(|error| conversion_error(column, Type::Text, std::io::Error::other(error)))
}

fn parse_visual_kind(value: String, column: usize) -> rusqlite::Result<VisualKind> {
    VisualKind::try_from(value.as_str())
        .map_err(|error| conversion_error(column, Type::Text, std::io::Error::other(error)))
}

fn parse_embedding_transform(value: String, column: usize) -> rusqlite::Result<EmbeddingTransform> {
    EmbeddingTransform::try_from(value.as_str())
        .map_err(|error| conversion_error(column, Type::Text, std::io::Error::other(error)))
}

fn parse_index_status(value: String, column: usize) -> rusqlite::Result<IndexStatus> {
    IndexStatus::try_from(value.as_str())
        .map_err(|error| conversion_error(column, Type::Text, std::io::Error::other(error)))
}

fn parse_source_availability(value: String, column: usize) -> rusqlite::Result<SourceAvailability> {
    SourceAvailability::try_from(value.as_str())
        .map_err(|error| conversion_error(column, Type::Text, std::io::Error::other(error)))
}

fn parse_media_availability(value: String, column: usize) -> rusqlite::Result<MediaAvailability> {
    MediaAvailability::try_from(value.as_str())
        .map_err(|error| conversion_error(column, Type::Text, std::io::Error::other(error)))
}

fn parse_note_embedding_state(
    value: String,
    column: usize,
) -> rusqlite::Result<NoteEmbeddingState> {
    NoteEmbeddingState::try_from(value.as_str())
        .map_err(|error| conversion_error(column, Type::Text, std::io::Error::other(error)))
}

fn conversion_error(
    column: usize,
    kind: Type,
    error: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, kind, Box::new(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_EMBEDDING_DIMENSIONS as EMBEDDING_DIMENSIONS;
    use tempfile::TempDir;

    fn test_repository() -> (TempDir, CatalogRepository, Source) {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source_path = directory.path().join("library");
        std::fs::create_dir(&source_path).expect("source directory");
        let database = Arc::new(
            Database::open(directory.path().join("recall.sqlite3")).expect("test database"),
        );
        let repository = CatalogRepository::new(database);
        let source = repository.add_source(&source_path).expect("test source");
        (directory, repository, source)
    }

    fn candidate(modified_at: DateTime<Utc>, hash: &str) -> DiscoveredMedia {
        DiscoveredMedia {
            relative_path: PathBuf::from("photo.jpg"),
            filename: "photo.jpg".into(),
            mime_type: "image/jpeg".into(),
            media_type: MediaType::Image,
            source_format: "jpeg".into(),
            file_size: 42,
            modified_at,
            content_hash: hash.into(),
            fingerprint_unchanged: false,
        }
    }

    #[test]
    fn embedding_encoding_is_little_endian_f32() {
        assert_eq!(
            embedding_bytes(&[1.0, -2.0]),
            [1.0_f32.to_le_bytes(), (-2.0_f32).to_le_bytes()].concat()
        );
    }

    #[test]
    fn embedding_batch_state_survives_restart_and_prevents_duplicate_submission_records() {
        let (directory, repository, source) = test_repository();
        let item = repository
            .upsert_discovered(source.id, &candidate(Utc::now(), "batch-hash"))
            .unwrap();
        let input = EmbeddingUnitInput {
            kind: EmbeddingKind::Metadata,
            representation: "file_metadata",
            source_role: "original",
            modality: "text",
            scope: "whole_file",
            ordinal: 0,
            start_ms: None,
            end_ms: None,
            input_mime_type: "text/plain",
            input_hash: "metadata-batch-hash",
            transform: EmbeddingTransform::Original,
            strategy_version: 1,
        };
        let (unit_row_id, _) = repository
            .ensure_embedding_unit(item.row_id, &input)
            .unwrap();
        let items = [EmbeddingBatchItemInput {
            embedding_unit_row_id: unit_row_id,
            request_key: "unit-metadata-1".into(),
            kind: EmbeddingKind::Metadata,
            input_hash: input.input_hash.into(),
        }];
        let batch = repository
            .create_embedding_batch(EmbeddingBatchMode::Jsonl, "request-set-hash", 1, &items)
            .unwrap();
        let duplicate = repository
            .create_embedding_batch(EmbeddingBatchMode::Jsonl, "request-set-hash", 1, &items)
            .unwrap();
        assert_eq!(batch.id, duplicate.id);
        assert!(repository.set_embedding_dimensions(1_536).is_err());
        repository
            .transition_embedding_batch(batch.id, EmbeddingBatchState::Submitting, None)
            .unwrap();

        drop(repository);
        let reopened = CatalogRepository::new(Arc::new(
            Database::open(directory.path().join("recall.sqlite3")).unwrap(),
        ));
        let recovered = reopened.recoverable_embedding_batches().unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].state, EmbeddingBatchState::Submitting);
        reopened
            .transition_embedding_batch(
                batch.id,
                EmbeddingBatchState::Uncertain,
                Some("submission response was interrupted"),
            )
            .unwrap();
        reopened
            .mark_embedding_batch_submitted(batch.id, "batches/provider-42", Some("files/input-42"))
            .unwrap();
        for state in [
            EmbeddingBatchState::Running,
            EmbeddingBatchState::Succeeded,
            EmbeddingBatchState::Importing,
        ] {
            reopened
                .transition_embedding_batch(batch.id, state, None)
                .unwrap();
        }
        reopened
            .store_unit_embedding(
                unit_row_id,
                EmbeddingKind::Metadata,
                input.input_hash,
                &vec![0.0; EMBEDDING_DIMENSIONS],
            )
            .unwrap();
        reopened.refresh_media_status_for_unit(unit_row_id).unwrap();
        reopened
            .mark_embedding_batch_item(batch.id, 0, "imported", None)
            .unwrap();
        reopened
            .transition_embedding_batch(batch.id, EmbeddingBatchState::Completed, None)
            .unwrap();
        assert_eq!(
            reopened.get_media(item.id).unwrap().index_status,
            IndexStatus::Ready
        );
        assert!(reopened.recoverable_embedding_batches().unwrap().is_empty());
        assert!(reopened.set_embedding_dimensions(1_536).is_ok());
        assert!(reopened
            .transition_embedding_batch(batch.id, EmbeddingBatchState::Running, None)
            .is_err());
    }

    #[test]
    fn migration_and_sqlite_vector_search_work() {
        let (_directory, repository, source) = test_repository();
        let item = repository
            .upsert_discovered(source.id, &candidate(Utc::now(), "hash-a"))
            .expect("catalog item");
        let mut vector = vec![0.0; EMBEDDING_DIMENSIONS];
        vector[0] = 1.0;
        repository
            .store_embedding(item.row_id, EmbeddingKind::Content, &vector)
            .expect("content vector");
        repository
            .store_embedding(item.row_id, EmbeddingKind::Metadata, &vector)
            .expect("metadata vector");
        repository
            .rebuild_vector_indexes()
            .expect("quantized indexes");

        assert_eq!(
            repository.embedding_presence(item.row_id).unwrap(),
            (true, true)
        );
        let ranked = repository
            .search_vectors(EmbeddingKind::Content, &vector, 10)
            .expect("vector search");
        assert_eq!(
            ranked.first().map(|row| row.media_row_id),
            Some(item.row_id)
        );
        assert!(ranked[0]._distance.abs() < f32::EPSILON);
    }

    #[test]
    fn api_usage_summary_prices_standard_and_batch_tokens_without_duplicates() {
        let (_directory, repository, _source) = test_repository();
        repository
            .record_api_usage(
                "standard-1",
                "query",
                "standard",
                1,
                &ApiTokenUsage {
                    text_tokens: 1_000_000,
                    ..ApiTokenUsage::default()
                },
            )
            .unwrap();
        repository
            .record_api_usage(
                "batch-1",
                "async_batch",
                "batch",
                1,
                &ApiTokenUsage {
                    image_tokens: 1_000_000,
                    ..ApiTokenUsage::default()
                },
            )
            .unwrap();
        repository
            .record_api_usage(
                "batch-1",
                "async_batch",
                "batch",
                1,
                &ApiTokenUsage {
                    image_tokens: 1_000_000,
                    ..ApiTokenUsage::default()
                },
            )
            .unwrap();

        let summary = repository.api_usage_summary().unwrap();
        assert_eq!(summary.all_time.request_count, 2);
        assert_eq!(summary.all_time.token_count, 2_000_000);
        assert!((summary.all_time.estimated_cost_usd - 0.425).abs() < f64::EPSILON);
        assert!(summary.tracked_since.is_some());
    }

    #[test]
    fn changed_media_invalidates_both_vectors_but_keeps_identity() {
        let (_directory, repository, source) = test_repository();
        let modified_at = Utc::now();
        let item = repository
            .upsert_discovered(source.id, &candidate(modified_at, "hash-a"))
            .unwrap();
        let vector = vec![0.0; EMBEDDING_DIMENSIONS];
        repository
            .store_embedding(item.row_id, EmbeddingKind::Content, &vector)
            .unwrap();
        repository
            .store_embedding(item.row_id, EmbeddingKind::Metadata, &vector)
            .unwrap();
        repository
            .set_status(item.id, IndexStatus::Ready, None)
            .unwrap();

        let unchanged = repository
            .upsert_discovered(source.id, &candidate(modified_at, "hash-a"))
            .unwrap();
        assert_eq!(unchanged.index_status, IndexStatus::Ready);
        assert_eq!(
            repository.embedding_presence(item.row_id).unwrap(),
            (true, true)
        );

        let changed = repository
            .upsert_discovered(source.id, &candidate(modified_at, "hash-b"))
            .unwrap();
        assert_eq!(changed.id, item.id);
        assert_eq!(changed.index_status, IndexStatus::Pending);
        assert_eq!(
            repository.embedding_presence(item.row_id).unwrap(),
            (false, false)
        );
    }

    #[test]
    fn bulk_unchanged_reconciliation_touches_only_ready_consistent_media() {
        let (_directory, repository, source) = test_repository();
        let modified_at = Utc::now();
        let first_generation = repository.begin_source_scan(source.id).unwrap();
        let item = repository
            .upsert_discovered_for_scan(
                source.id,
                &candidate(modified_at, "hash-a"),
                Some(first_generation),
            )
            .unwrap();
        let vector = vec![0.0; EMBEDDING_DIMENSIONS];
        repository
            .store_embedding(item.row_id, EmbeddingKind::Content, &vector)
            .unwrap();
        repository
            .store_embedding(item.row_id, EmbeddingKind::Metadata, &vector)
            .unwrap();
        repository
            .set_status(item.id, IndexStatus::Ready, None)
            .unwrap();
        repository
            .finish_source_scan(source.id, first_generation, true)
            .unwrap();

        let second_generation = repository.begin_source_scan(source.id).unwrap();
        let mut unchanged = candidate(modified_at, "hash-a");
        unchanged.fingerprint_unchanged = true;
        let skipped = repository
            .mark_unchanged_ready_for_scan(source.id, second_generation, &[&unchanged], 1)
            .unwrap();

        assert_eq!(skipped, HashSet::from([PathBuf::from("photo.jpg")]));
        assert!(repository
            .finish_source_scan(source.id, second_generation, true)
            .unwrap()
            .is_empty());
        let reconciled = repository.get_media(item.id).unwrap();
        assert_eq!(reconciled.index_status, IndexStatus::Ready);
        assert_eq!(reconciled.availability, MediaAvailability::Available);

        let third_generation = repository.begin_source_scan(source.id).unwrap();
        let outdated = repository
            .mark_unchanged_ready_for_scan(source.id, third_generation, &[&unchanged], 2)
            .unwrap();
        assert!(outdated.is_empty());
        assert_eq!(
            repository.get_media(item.id).unwrap().index_status,
            IndexStatus::Pending
        );
        assert_eq!(
            repository.embedding_presence(item.row_id).unwrap(),
            (false, false)
        );
    }

    #[test]
    fn bulk_unchanged_reconciliation_rejects_incomplete_or_mismatched_state() {
        let (_directory, repository, source) = test_repository();
        let modified_at = Utc::now();
        let first_generation = repository.begin_source_scan(source.id).unwrap();
        let item = repository
            .upsert_discovered_for_scan(
                source.id,
                &candidate(modified_at, "hash-a"),
                Some(first_generation),
            )
            .unwrap();
        repository
            .store_embedding(
                item.row_id,
                EmbeddingKind::Content,
                &vec![0.0; EMBEDDING_DIMENSIONS],
            )
            .unwrap();
        repository
            .set_status(item.id, IndexStatus::Ready, None)
            .unwrap();
        repository
            .finish_source_scan(source.id, first_generation, true)
            .unwrap();

        let second_generation = repository.begin_source_scan(source.id).unwrap();
        let mut incomplete = candidate(modified_at, "hash-a");
        incomplete.fingerprint_unchanged = true;
        let mut mismatched = candidate(modified_at, "different-hash");
        mismatched.fingerprint_unchanged = true;
        assert!(repository
            .mark_unchanged_ready_for_scan(source.id, second_generation, &[&incomplete], 1)
            .unwrap()
            .is_empty());
        assert!(repository
            .mark_unchanged_ready_for_scan(source.id, second_generation, &[&mismatched], 1)
            .unwrap()
            .is_empty());

        let fallback = repository
            .upsert_discovered_for_scan(source.id, &incomplete, Some(second_generation))
            .unwrap();
        assert_eq!(fallback.index_status, IndexStatus::Pending);
    }

    #[test]
    fn operation_progress_can_advance_in_one_batch() {
        let (_directory, repository, source) = test_repository();
        let operation = repository.create_operation(source.id, "scan").unwrap();
        repository.set_operation_total(operation.id, 10).unwrap();

        let progress = repository
            .advance_operation_by(operation.id, Some(Path::new("last.jpg")), 7, 2)
            .unwrap();

        assert_eq!(progress.completed_items, 7);
        assert_eq!(progress.failed_items, 2);
        assert_eq!(progress.current_path, Some(PathBuf::from("last.jpg")));
    }

    #[test]
    fn complete_reconciliation_marks_missing_without_deleting_catalog_data() {
        let (directory, repository, source) = test_repository();
        let path = source.root_path.join("photo.jpg");
        std::fs::write(&path, b"photo").unwrap();
        let generation = repository.begin_source_scan(source.id).unwrap();
        let item = repository
            .upsert_discovered_for_scan(
                source.id,
                &candidate(Utc::now(), "hash-a"),
                Some(generation),
            )
            .unwrap();
        repository
            .finish_source_scan(source.id, generation, true)
            .unwrap();
        std::fs::remove_file(path).unwrap();

        let generation = repository.begin_source_scan(source.id).unwrap();
        let missing = repository
            .finish_source_scan(source.id, generation, true)
            .unwrap();
        assert_eq!(missing, vec![item.id]);
        assert_eq!(
            repository.get_media(item.id).unwrap().availability,
            MediaAvailability::Missing
        );
        assert_eq!(repository.list_media(None, None, 0, 10).unwrap().total, 0);
        drop(directory);
    }

    #[test]
    fn incomplete_reconciliation_never_marks_unseen_items_missing() {
        let (_directory, repository, source) = test_repository();
        std::fs::write(source.root_path.join("photo.jpg"), b"photo").unwrap();
        let first = repository.begin_source_scan(source.id).unwrap();
        let item = repository
            .upsert_discovered_for_scan(source.id, &candidate(Utc::now(), "hash-a"), Some(first))
            .unwrap();
        repository
            .finish_source_scan(source.id, first, true)
            .unwrap();

        let second = repository.begin_source_scan(source.id).unwrap();
        repository
            .finish_source_scan(source.id, second, false)
            .unwrap();
        assert_eq!(
            repository.get_media(item.id).unwrap().availability,
            MediaAvailability::Available
        );
        assert_eq!(
            repository.get_source(source.id).unwrap().availability,
            SourceAvailability::Degraded
        );
    }

    #[test]
    fn unique_hash_move_preserves_identity_and_content_embedding() {
        let (_directory, repository, source) = test_repository();
        let old_path = source.root_path.join("photo.jpg");
        std::fs::write(&old_path, b"photo").unwrap();
        let first_generation = repository.begin_source_scan(source.id).unwrap();
        let item = repository
            .upsert_discovered_for_scan(
                source.id,
                &candidate(Utc::now(), "hash-a"),
                Some(first_generation),
            )
            .unwrap();
        let vector = vec![0.0; EMBEDDING_DIMENSIONS];
        repository
            .store_embedding(item.row_id, EmbeddingKind::Content, &vector)
            .unwrap();
        repository
            .store_embedding(item.row_id, EmbeddingKind::Metadata, &vector)
            .unwrap();
        repository
            .set_status(item.id, IndexStatus::Ready, None)
            .unwrap();
        repository
            .finish_source_scan(source.id, first_generation, true)
            .unwrap();

        let new_path = source.root_path.join("moved.jpg");
        std::fs::rename(old_path, &new_path).unwrap();
        let second_generation = repository.begin_source_scan(source.id).unwrap();
        let mut moved = candidate(item.modified_at, "hash-a");
        moved.relative_path = "moved.jpg".into();
        moved.filename = "moved.jpg".into();
        let relocated = repository
            .upsert_discovered_for_scan(source.id, &moved, Some(second_generation))
            .unwrap();

        assert_eq!(relocated.id, item.id);
        assert_eq!(relocated.relative_path, PathBuf::from("moved.jpg"));
        assert_eq!(relocated.index_status, IndexStatus::Partial);
        assert_eq!(
            repository.embedding_presence(item.row_id).unwrap(),
            (true, false)
        );
        assert!(repository
            .finish_source_scan(source.id, second_generation, true)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn unique_hash_move_between_sources_preserves_identity() {
        let (directory, repository, source) = test_repository();
        let second_root = directory.path().join("second-library");
        std::fs::create_dir(&second_root).unwrap();
        let second_source = repository.add_source(&second_root).unwrap();
        let original = source.root_path.join("photo.jpg");
        std::fs::write(&original, b"photo").unwrap();
        let first_generation = repository.begin_source_scan(source.id).unwrap();
        let item = repository
            .upsert_discovered_for_scan(
                source.id,
                &candidate(Utc::now(), "hash-a"),
                Some(first_generation),
            )
            .unwrap();
        repository
            .finish_source_scan(source.id, first_generation, true)
            .unwrap();

        std::fs::rename(original, second_root.join("photo.jpg")).unwrap();
        let second_generation = repository.begin_source_scan(second_source.id).unwrap();
        let moved = repository
            .upsert_discovered_for_scan(
                second_source.id,
                &candidate(item.modified_at, "hash-a"),
                Some(second_generation),
            )
            .unwrap();

        assert_eq!(moved.id, item.id);
        assert_eq!(moved.source_id, second_source.id);
        assert!(repository
            .finish_source_scan(second_source.id, second_generation, true)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn temporal_embedding_unit_links_search_hit_back_to_file_and_timestamp() {
        let (_directory, repository, source) = test_repository();
        let item = repository
            .upsert_discovered(source.id, &candidate(Utc::now(), "video-hash"))
            .unwrap();
        let input = EmbeddingUnitInput {
            kind: EmbeddingKind::Content,
            representation: "audio",
            source_role: "extracted_video_audio",
            modality: "audio",
            scope: "temporal",
            ordinal: 2,
            start_ms: Some(350_000),
            end_ms: Some(410_000),
            input_mime_type: "audio/mpeg",
            input_hash: "segment-hash",
            transform: EmbeddingTransform::AudioClip,
            strategy_version: 1,
        };
        let (unit_row_id, ready) = repository
            .ensure_embedding_unit(item.row_id, &input)
            .unwrap();
        assert!(!ready);
        let mut vector = vec![0.0; EMBEDDING_DIMENSIONS];
        vector[7] = 1.0;
        repository
            .store_unit_embedding(
                unit_row_id,
                EmbeddingKind::Content,
                input.input_hash,
                &vector,
            )
            .unwrap();

        let hit = repository
            .search_vectors(EmbeddingKind::Content, &vector, 1)
            .unwrap()
            .remove(0);
        assert_eq!(hit.media_row_id, item.row_id);
        assert_eq!(hit.representation, "audio");
        assert_eq!((hit.start_ms, hit.end_ms), (Some(350_000), Some(410_000)));
        let indexing = repository.get_media_indexing(item.id).unwrap();
        assert_eq!(indexing.coverage.ready, 1);
        assert_eq!(indexing.units[0].id, hit.embedding_unit_id);
    }

    #[test]
    fn source_path_rejects_traversal() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("library");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("photo.jpg"), b"fixture").unwrap();
        assert_eq!(
            checked_source_path(&root, Path::new("photo.jpg")).unwrap(),
            root.canonicalize().unwrap().join("photo.jpg")
        );
        assert!(checked_source_path(&root, Path::new("../outside.jpg")).is_err());
    }

    #[test]
    fn rejects_wrong_vector_dimensions() {
        let (_directory, repository, source) = test_repository();
        let item = repository
            .upsert_discovered(source.id, &candidate(Utc::now(), "hash-a"))
            .unwrap();
        assert!(repository
            .store_embedding(item.row_id, EmbeddingKind::Content, &[0.0; 4])
            .is_err());
    }

    #[test]
    fn nested_source_rules_hide_and_restore_retained_items() {
        let (_directory, repository, source) = test_repository();
        let mut excluded = candidate(Utc::now(), "excluded");
        excluded.relative_path = PathBuf::from("Trips/private/photo.jpg");
        excluded.filename = "photo.jpg".into();
        let excluded = repository.upsert_discovered(source.id, &excluded).unwrap();
        let mut restored = candidate(Utc::now(), "restored");
        restored.relative_path = PathBuf::from("Trips/private/keep/photo.jpg");
        restored.filename = "photo.jpg".into();
        let restored = repository.upsert_discovered(source.id, &restored).unwrap();

        repository
            .apply_source_rules(
                source.id,
                &[
                    (PathBuf::from("Trips/private"), SourceRuleAction::Exclude),
                    (
                        PathBuf::from("Trips/private/keep"),
                        SourceRuleAction::Include,
                    ),
                ],
            )
            .unwrap();

        assert!(!repository.get_media(excluded.id).unwrap().in_scope);
        assert!(repository.get_media(restored.id).unwrap().in_scope);
        let visible = repository.list_media(None, None, 0, 10).unwrap();
        assert_eq!(visible.items.len(), 1);
        assert_eq!(visible.items[0].id, restored.id);
    }

    #[test]
    fn folder_groups_scope_multiple_sources_without_owning_media() {
        let (directory, repository, first_source) = test_repository();
        let mut first = candidate(Utc::now(), "first");
        first.relative_path = PathBuf::from("Selected/first.jpg");
        first.filename = "first.jpg".into();
        let first = repository
            .upsert_discovered(first_source.id, &first)
            .unwrap();
        let second_root = directory.path().join("second");
        std::fs::create_dir(&second_root).unwrap();
        let second_source = repository.add_source(&second_root).unwrap();
        let mut second = candidate(Utc::now(), "second");
        second.relative_path = PathBuf::from("Selected/second.jpg");
        second.filename = "second.jpg".into();
        let second = repository
            .upsert_discovered(second_source.id, &second)
            .unwrap();
        let group = repository.create_folder_group("Both").unwrap();
        repository
            .replace_folder_group_folders(
                group.id,
                &[
                    FolderReference {
                        source_id: first_source.id,
                        relative_folder: PathBuf::from("Selected"),
                    },
                    FolderReference {
                        source_id: second_source.id,
                        relative_folder: PathBuf::from("Selected"),
                    },
                ],
            )
            .unwrap();

        let scoped = repository
            .list_media_scoped(None, Some(group.id), None, 0, 10)
            .unwrap();
        assert_eq!(scoped.total, 2);
        repository.delete_folder_group(group.id).unwrap();
        assert_eq!(repository.get_media(first.id).unwrap().id, first.id);
        assert_eq!(repository.get_media(second.id).unwrap().id, second.id);
    }

    #[test]
    fn note_reembedding_keeps_old_vector_until_atomic_replacement() {
        let (_directory, repository, source) = test_repository();
        let item = repository
            .upsert_discovered(source.id, &candidate(Utc::now(), "note-hash"))
            .unwrap();
        let input = EmbeddingUnitInput {
            kind: EmbeddingKind::Metadata,
            representation: "file_metadata",
            source_role: "original",
            modality: "text",
            scope: "whole_file",
            ordinal: 0,
            start_ms: None,
            end_ms: None,
            input_mime_type: "text/plain",
            input_hash: "old-note",
            transform: EmbeddingTransform::Original,
            strategy_version: 1,
        };
        let (unit_row_id, _) = repository
            .ensure_embedding_unit(item.row_id, &input)
            .unwrap();
        let mut old_vector = vec![0.0; EMBEDDING_DIMENSIONS];
        old_vector[4] = 1.0;
        repository
            .store_unit_embedding(
                unit_row_id,
                EmbeddingKind::Metadata,
                input.input_hash,
                &old_vector,
            )
            .unwrap();

        let saved = repository
            .save_media_note(item.id, "  remembered waterfall  ")
            .unwrap();
        assert_eq!(saved.user_note, "remembered waterfall");
        assert_eq!(saved.note_embedding_state, NoteEmbeddingState::Pending);
        let replacement = EmbeddingUnitInput {
            input_hash: "new-note",
            ..input
        };
        repository
            .ensure_embedding_unit(item.row_id, &replacement)
            .unwrap();
        assert_eq!(
            repository
                .search_vectors(EmbeddingKind::Metadata, &old_vector, 1)
                .unwrap()[0]
                .media_row_id,
            item.row_id
        );

        let mut new_vector = vec![0.0; EMBEDDING_DIMENSIONS];
        new_vector[9] = 1.0;
        repository
            .store_unit_embedding(
                unit_row_id,
                EmbeddingKind::Metadata,
                replacement.input_hash,
                &new_vector,
            )
            .unwrap();
        assert_eq!(
            repository.get_media(item.id).unwrap().note_embedding_state,
            NoteEmbeddingState::Current
        );
    }

    #[test]
    fn terminal_failure_stays_suppressed_until_explicit_retry_or_resolution() {
        let (_directory, repository, source) = test_repository();
        let media = candidate(Utc::now(), "terminal-hash");
        let item = repository.upsert_discovered(source.id, &media).unwrap();
        repository
            .record_index_failure(
                source.id,
                Some(item.id),
                Some(&media.relative_path),
                "local",
                "unreadable_file",
                "decode_failed",
                false,
                "Couldn’t decode file",
            )
            .unwrap();

        assert_eq!(
            repository.terminal_failure_paths(source.id).unwrap(),
            HashSet::from([media.relative_path.clone()])
        );
        assert_eq!(repository.queue_snapshot().unwrap().active_issue_count, 1);

        assert_eq!(
            repository
                .request_failure_retries(&[repository
                    .list_index_failures(None, None, None, None, false)
                    .unwrap()[0]
                    .id])
                .unwrap(),
            vec![source.id]
        );
        assert!(repository
            .terminal_failure_paths(source.id)
            .unwrap()
            .is_empty());

        repository
            .resolve_failures_for_media(item.id, None, "indexed")
            .unwrap();
        assert!(repository
            .list_index_failures(None, None, None, None, false)
            .unwrap()
            .is_empty());
        let history = repository
            .list_index_failures(None, None, None, None, true)
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].resolution.as_deref(), Some("indexed"));
    }
}
