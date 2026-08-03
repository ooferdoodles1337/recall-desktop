use std::{
    ffi::{CStr, CString},
    os::raw::c_char,
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Once,
    },
};

use chrono::Utc;
use rusqlite::{ffi, params, Connection};
use sqlite_vec::sqlite3_vec_init;

use crate::error::{RecallError, Result};

const INITIAL_MIGRATION: &str = include_str!("../migrations/0001_initial.sql");
const SQLITE_VECTOR_MIGRATION: &str = include_str!("../migrations/0002_sqlite_vector.sql");
const DIMENSIONS_768_MIGRATION: &str =
    include_str!("../migrations/0005_embedding_dimensions_768.sql");
const MEDIA_FORMATS_MIGRATION: &str = include_str!("../migrations/0006_media_formats.sql");
const EMBEDDING_SETTINGS_MIGRATION: &str =
    include_str!("../migrations/0007_embedding_dimension_setting.sql");
const ASSET_EMBEDDING_UNITS_MIGRATION: &str =
    include_str!("../migrations/0008_asset_embedding_units.sql");
const SOURCE_MONITORING_MIGRATION: &str = include_str!("../migrations/0009_source_monitoring.sql");
const EMBEDDING_BATCHES_MIGRATION: &str = include_str!("../migrations/0010_embedding_batches.sql");
const API_USAGE_MIGRATION: &str = include_str!("../migrations/0011_api_usage.sql");
const CONTROLLED_SEMANTIC_CATALOG_MIGRATION: &str =
    include_str!("../migrations/0012_controlled_semantic_catalog.sql");
const FAILURE_LIFECYCLE_MIGRATION: &str = include_str!("../migrations/0013_failure_lifecycle.sql");
static REGISTER_SQLITE_VEC: Once = Once::new();

#[derive(Debug)]
pub struct Database {
    path: PathBuf,
    vector_extension: PathBuf,
    embedding_dimensions: Arc<AtomicUsize>,
}

impl Database {
    pub fn open(path: PathBuf) -> Result<Self> {
        Self::open_with_vector_extension(path, default_vector_extension_path())
    }

    pub fn open_with_vector_extension(path: PathBuf, vector_extension: PathBuf) -> Result<Self> {
        register_sqlite_vec();
        let database = Self {
            path,
            vector_extension,
            embedding_dimensions: Arc::new(AtomicUsize::new(
                crate::config::DEFAULT_EMBEDDING_DIMENSIONS,
            )),
        };
        let mut connection = database.connect_uninitialized()?;
        database.migrate(&mut connection)?;
        let dimensions = read_embedding_dimensions(&connection)?;
        crate::config::validate_embedding_dimensions(dimensions)?;
        database
            .embedding_dimensions
            .store(dimensions, Ordering::SeqCst);
        drop(connection);
        let connection = database.connect_uninitialized()?;
        initialize_vector_tables_with_dimensions(&connection, dimensions)?;
        preload_clean_indexes(&connection)?;
        database.mark_interrupted_operations(&connection)?;
        Ok(database)
    }

    pub fn connect(&self) -> Result<Connection> {
        let connection = self.connect_uninitialized()?;
        initialize_vector_tables_with_dimensions(&connection, self.embedding_dimensions())?;
        Ok(connection)
    }

    pub fn embedding_dimensions(&self) -> usize {
        self.embedding_dimensions.load(Ordering::SeqCst)
    }

    pub fn embedding_dimensions_handle(&self) -> Arc<AtomicUsize> {
        self.embedding_dimensions.clone()
    }

    pub fn set_embedding_dimensions(&self, dimensions: usize) -> Result<DimensionChange> {
        crate::config::validate_embedding_dimensions(dimensions)?;
        let previous = self.embedding_dimensions();
        if dimensions == previous {
            return Ok(DimensionChange {
                previous_dimensions: previous,
                embedding_dimensions: dimensions,
                reindex_required: false,
            });
        }

        // vector_init binds a table's dimension for the lifetime of a connection.
        // Use a fresh, uninitialized connection so the rebuilt tables can be
        // registered at their new dimension exactly once.
        let mut connection = self.connect_uninitialized()?;
        let running: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM operations WHERE status = 'running') OR
                    EXISTS(SELECT 1 FROM embedding_batch_jobs
                           WHERE state NOT IN ('failed', 'canceled', 'expired', 'completed'))",
            [],
            |row| row.get(0),
        )?;
        if running {
            return Err(RecallError::InvalidInput(
                "wait for the active indexing operation before changing embedding dimensions"
                    .into(),
            ));
        }

        cleanup_vector_indexes(&connection);
        let preserve_prefixes = dimensions < previous;
        let byte_length = dimensions * std::mem::size_of::<f32>();
        let transaction = connection.transaction()?;
        for (table, kind) in [
            ("content_vectors", "content"),
            ("metadata_vectors", "metadata"),
        ] {
            let next = format!("{table}_next");
            transaction.execute_batch(&format!(
                "DROP TABLE IF EXISTS {next};
                 CREATE TABLE {next} (
                    embedding_row_id INTEGER PRIMARY KEY REFERENCES embeddings(row_id) ON DELETE CASCADE,
                    embedding BLOB NOT NULL CHECK(length(embedding) = {byte_length})
                 );"
            ))?;
            if preserve_prefixes {
                transaction.execute(
                    &format!(
                        "INSERT INTO {next}(embedding_row_id, embedding)
                         SELECT vectors.embedding_row_id, substr(vectors.embedding, 1, ?1)
                         FROM {table} vectors
                         JOIN embeddings metadata ON metadata.row_id = vectors.embedding_row_id
                         JOIN embedding_units units ON units.row_id = metadata.unit_row_id
                         WHERE units.kind = ?2 AND metadata.model = ?3
                           AND metadata.dimensions = ?4 AND metadata.prompt_version = ?5"
                    ),
                    params![
                        byte_length as i64,
                        kind,
                        crate::config::MODEL_ID,
                        previous as i64,
                        crate::config::PROMPT_VERSION,
                    ],
                )?;
            }
            transaction.execute_batch(&format!(
                "DROP TABLE {table}; ALTER TABLE {next} RENAME TO {table};"
            ))?;
        }

        if preserve_prefixes {
            transaction.execute(
                "UPDATE embeddings SET dimensions = ?1
                 WHERE model = ?2 AND dimensions = ?3 AND prompt_version = ?4",
                params![
                    dimensions as i64,
                    crate::config::MODEL_ID,
                    previous as i64,
                    crate::config::PROMPT_VERSION,
                ],
            )?;
            transaction.execute(
                "DELETE FROM embeddings WHERE dimensions != ?1",
                [dimensions as i64],
            )?;
            transaction.execute_batch(
                "UPDATE media_items
                 SET index_status = 'pending', index_error = NULL, updated_at = CURRENT_TIMESTAMP
                 WHERE NOT EXISTS (
                    SELECT 1 FROM embedding_units u
                    JOIN embeddings e ON e.unit_row_id = u.row_id
                    JOIN content_vectors c ON c.embedding_row_id = e.row_id
                    WHERE u.media_row_id = media_items.row_id AND u.kind = 'content'
                 ) OR NOT EXISTS (
                    SELECT 1 FROM embedding_units u
                    JOIN embeddings e ON e.unit_row_id = u.row_id
                    JOIN metadata_vectors m ON m.embedding_row_id = e.row_id
                    WHERE u.media_row_id = media_items.row_id AND u.kind = 'metadata'
                 );",
            )?;
        } else {
            transaction.execute("DELETE FROM embeddings", [])?;
            transaction.execute(
                "UPDATE embedding_units SET status = 'pending', last_error = NULL, updated_at = ?1",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.execute_batch(
                "UPDATE media_items
                 SET index_status = 'pending', index_error = NULL, updated_at = CURRENT_TIMESTAMP;",
            )?;
        }
        transaction.execute(
            "UPDATE app_settings SET value = ?1, updated_at = ?2
             WHERE key = 'embedding_dimensions'",
            params![dimensions.to_string(), Utc::now().to_rfc3339()],
        )?;
        transaction.execute(
            "UPDATE vector_index_state SET dirty = 1, updated_at = ?1",
            [Utc::now().to_rfc3339()],
        )?;
        initialize_vector_tables_with_dimensions(&transaction, dimensions)?;
        transaction.commit()?;
        self.embedding_dimensions
            .store(dimensions, Ordering::SeqCst);
        Ok(DimensionChange {
            previous_dimensions: previous,
            embedding_dimensions: dimensions,
            reindex_required: dimensions > previous,
        })
    }

    fn connect_uninitialized(&self) -> Result<Connection> {
        let connection = Connection::open(&self.path)?;
        load_sqlite_vector(&connection, &self.vector_extension)?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(connection)
    }

    fn migrate(&self, connection: &mut Connection) -> Result<()> {
        let mut current = connection
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0);

        if current == 0 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(INITIAL_MIGRATION)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (6, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            current = 6;
        }

        if current < 2 {
            let schema: String = connection.query_row(
                "SELECT COALESCE(sql, '') FROM sqlite_schema WHERE name = 'content_vectors'",
                [],
                |row| row.get(0),
            )?;
            let transaction = connection.transaction()?;
            if schema.to_ascii_lowercase().contains("using vec0") {
                transaction.execute_batch(SQLITE_VECTOR_MIGRATION)?;
            }
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (2, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            current = 2;
        }

        if current < 5 {
            let metadata_schema: String = connection.query_row(
                "SELECT COALESCE(sql, '') FROM sqlite_schema WHERE name = 'embedding_metadata'",
                [],
                |row| row.get(0),
            )?;
            let legacy_dimensions = if metadata_schema.contains("dimensions = 768") {
                768
            } else {
                3_072
            };
            initialize_vector_tables_with_dimensions(connection, legacy_dimensions)?;
            for table in ["content_vectors", "metadata_vectors"] {
                if let Err(error) = connection.query_row(
                    "SELECT vector_quantize_cleanup(?1, 'embedding')",
                    [table],
                    |_| Ok(()),
                ) {
                    tracing::debug!(table, error = %error, "legacy vector acceleration was not present");
                }
            }
            let transaction = connection.transaction()?;
            transaction.execute_batch(DIMENSIONS_768_MIGRATION)?;
            transaction.commit()?;
            connection.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (5, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            current = 5;
        }

        if current < 6 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(MEDIA_FORMATS_MIGRATION)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (6, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            current = 6;
        }

        if current < 7 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(EMBEDDING_SETTINGS_MIGRATION)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (7, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            current = 7;
        }

        if current < 8 {
            connection.pragma_update(None, "foreign_keys", "OFF")?;
            let migration_result = (|| -> Result<()> {
                let transaction = connection.transaction()?;
                transaction.execute_batch(ASSET_EMBEDDING_UNITS_MIGRATION)?;
                transaction.execute(
                    "INSERT INTO schema_migrations(version, applied_at) VALUES (8, ?1)",
                    [Utc::now().to_rfc3339()],
                )?;
                transaction.commit()?;
                Ok(())
            })();
            connection.pragma_update(None, "foreign_keys", "ON")?;
            migration_result?;
            let violations: i64 = connection.query_row(
                "SELECT COUNT(*) FROM pragma_foreign_key_check",
                [],
                |row| row.get(0),
            )?;
            if violations != 0 {
                return Err(RecallError::Internal(format!(
                    "asset migration produced {violations} foreign-key violations"
                )));
            }
            current = 8;
        }

        if current < 9 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(SOURCE_MONITORING_MIGRATION)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (9, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            current = 9;
        }

        if current < 10 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(EMBEDDING_BATCHES_MIGRATION)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (10, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            current = 10;
        }

        if current < 11 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(API_USAGE_MIGRATION)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (11, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            current = 11;
        }

        if current < 12 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(CONTROLLED_SEMANTIC_CATALOG_MIGRATION)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (12, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            current = 12;
        }

        if current < 13 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(FAILURE_LIFECYCLE_MIGRATION)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (13, ?1)",
                [Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }

        let version: String =
            connection.query_row("SELECT vector_version()", [], |row| row.get(0))?;
        let backend: String =
            connection.query_row("SELECT vector_backend()", [], |row| row.get(0))?;
        tracing::info!(sqlite_vector_version = %version, backend, "opened Recall catalog");
        Ok(())
    }

    fn mark_interrupted_operations(&self, connection: &Connection) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        connection.execute(
            "UPDATE operations SET status = 'interrupted', finished_at = ?1, \
             error = 'Recall closed before this operation finished' WHERE status = 'running'",
            [&now],
        )?;
        connection.execute(
            "UPDATE indexing_jobs SET status = 'queued', started_at = NULL,
                    error = 'Recall closed before this job finished'
             WHERE status = 'running'",
            [],
        )?;
        connection.execute(
            "UPDATE indexing_work_items SET status = 'queued', updated_at = ?1
             WHERE status = 'active'",
            [&now],
        )?;
        Ok(())
    }
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DimensionChange {
    pub previous_dimensions: usize,
    pub embedding_dimensions: usize,
    pub reindex_required: bool,
}

fn read_embedding_dimensions(connection: &Connection) -> Result<usize> {
    let value: String = connection.query_row(
        "SELECT value FROM app_settings WHERE key = 'embedding_dimensions'",
        [],
        |row| row.get(0),
    )?;
    value.parse().map_err(|_| {
        RecallError::Internal(format!(
            "invalid embedding_dimensions setting in catalog: {value}"
        ))
    })
}

fn cleanup_vector_indexes(connection: &Connection) {
    for table in ["content_vectors", "metadata_vectors"] {
        if let Err(error) = connection.query_row(
            "SELECT vector_quantize_cleanup(?1, 'embedding')",
            [table],
            |_| Ok(()),
        ) {
            tracing::debug!(table, error = %error, "vector acceleration was not present");
        }
    }
}

fn register_sqlite_vec() {
    REGISTER_SQLITE_VEC.call_once(|| unsafe {
        let initializer = std::mem::transmute::<
            *const (),
            rusqlite::auto_extension::RawAutoExtension,
        >(sqlite3_vec_init as *const ());
        ffi::sqlite3_auto_extension(Some(initializer));
    });
}

fn default_vector_extension_path() -> PathBuf {
    std::env::var_os("RECALL_SQLITE_VECTOR_DLL")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("vendor")
                .join("sqlite-vector")
                .join(if cfg!(target_os = "windows") {
                    "vector.dll"
                } else if cfg!(target_os = "macos") {
                    "vector.dylib"
                } else {
                    "vector.so"
                })
        })
}

fn load_sqlite_vector(connection: &Connection, extension: &Path) -> Result<()> {
    if !extension.is_file() {
        return Err(RecallError::Internal(format!(
            "sqlite-vector extension is missing: {}",
            extension.display()
        )));
    }
    let path = CString::new(extension.to_string_lossy().as_bytes())
        .map_err(|_| RecallError::Internal("sqlite-vector path contains a null byte".into()))?;
    let mut error: *mut c_char = ptr::null_mut();
    let result = unsafe {
        let handle = connection.handle();
        if ffi::sqlite3_enable_load_extension(handle, 1) != ffi::SQLITE_OK {
            return Err(RecallError::Internal(
                "SQLite refused to enable trusted extension loading".into(),
            ));
        }
        let result = ffi::sqlite3_load_extension(handle, path.as_ptr(), ptr::null(), &mut error);
        let disable_result = ffi::sqlite3_enable_load_extension(handle, 0);
        if disable_result != ffi::SQLITE_OK {
            return Err(RecallError::Internal(
                "SQLite could not disable extension loading".into(),
            ));
        }
        result
    };
    if result == ffi::SQLITE_OK {
        return Ok(());
    }
    let message = if error.is_null() {
        format!("SQLite error code {result}")
    } else {
        unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned()
    };
    if !error.is_null() {
        unsafe { ffi::sqlite3_free(error.cast()) };
    }
    Err(RecallError::Internal(format!(
        "could not load sqlite-vector from {}: {message}",
        extension.display()
    )))
}

fn initialize_vector_tables_with_dimensions(
    connection: &Connection,
    dimensions: usize,
) -> Result<()> {
    for (table, kind) in [
        ("content_vectors", "content"),
        ("metadata_vectors", "metadata"),
    ] {
        let options = format!("type=FLOAT32,dimension={dimensions},distance=COSINE");
        connection.query_row(
            "SELECT vector_init(?1, 'embedding', ?2)",
            params![table, options],
            |_| Ok(()),
        )?;
        tracing::trace!(table, kind, "initialized sqlite-vector table");
    }
    Ok(())
}

fn preload_clean_indexes(connection: &Connection) -> Result<()> {
    let mut statement =
        connection.prepare("SELECT kind FROM vector_index_state WHERE dirty = 0 ORDER BY kind")?;
    let clean = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for kind in clean {
        let table = match kind.as_str() {
            "content" => "content_vectors",
            "metadata" => "metadata_vectors",
            _ => continue,
        };
        if let Err(error) = connection.query_row(
            "SELECT vector_quantize_preload(?1, 'embedding')",
            [table],
            |_| Ok(()),
        ) {
            tracing::warn!(table, error = %error, "could not preload vector index; exact search will be used");
            connection.execute(
                "UPDATE vector_index_state SET dirty = 1, updated_at = ?2 WHERE kind = ?1",
                params![kind, Utc::now().to_rfc3339()],
            )?;
        }
    }
    Ok(())
}

impl From<uuid::Error> for RecallError {
    fn from(error: uuid::Error) -> Self {
        Self::Internal(format!("invalid UUID in catalog: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use rusqlite::params;

    use super::*;
    use crate::config::DEFAULT_EMBEDDING_DIMENSIONS as EMBEDDING_DIMENSIONS;

    #[test]
    fn migration_is_idempotent_and_loads_sqlite_vector() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("catalog.sqlite3");
        Database::open(path.clone()).expect("initial migration");
        let database = Database::open(path).expect("repeat migration");
        let connection = database.connect().unwrap();
        assert_eq!(
            connection
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            13
        );
        assert!(!connection
            .query_row("SELECT vector_version()", [], |row| row.get::<_, String>(0))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn media_format_schema_keeps_source_and_presentation_semantics_separate() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(directory.path().join("formats.sqlite3")).unwrap();
        let connection = database.connect().unwrap();
        connection
            .execute(
                "INSERT INTO sources(id, name, root_path, created_at) VALUES ('source', 'Media', 'C:/Media', '2026-01-01T00:00:00Z')",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO media_items(
                    id, source_id, relative_path, filename, mime_type, media_type,
                    source_format, visual_kind, frame_count, file_size, modified_at,
                    content_hash, index_status, created_at, updated_at
                 ) VALUES (
                    'animated-gif', 'source', 'loop.gif', 'loop.gif', 'image/gif', 'image',
                    'gif', 'animation', 12, 10, '2026-01-01T00:00:00Z',
                    'hash', 'pending', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'
                 )",
                [],
            )
            .unwrap();
        let stored: (String, String, String, String, u32) = connection
            .query_row(
                "SELECT mime_type, media_type, source_format, visual_kind, frame_count
                 FROM media_items WHERE id = 'animated-gif'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            stored,
            (
                "image/gif".into(),
                "image".into(),
                "gif".into(),
                "animation".into(),
                12,
            )
        );
        let invalid = connection.execute(
            "UPDATE media_items SET media_type = 'video' WHERE id = 'animated-gif'",
            [],
        );
        assert!(
            invalid.is_err(),
            "an animated image must not become a source video"
        );
    }

    #[test]
    fn migration_from_pre_unit_schema_preserves_catalog_and_rebuilds_indexes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("legacy.sqlite3");
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch(INITIAL_MIGRATION).unwrap();
        connection
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES(6, CURRENT_TIMESTAMP)",
                [],
            )
            .unwrap();
        drop(connection);

        let database = Database::open(path).expect("upgrade legacy vectors");
        let connection = database.connect().unwrap();
        assert_eq!(
            connection
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            13
        );
        let vector_schema: String = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'content_vectors'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(vector_schema.contains("embedding_row_id"));
        let metadata_schema: String = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'embeddings'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(metadata_schema.contains("dimensions IN (768, 1536, 3072)"));
        assert_eq!(
            connection
                .query_row("SELECT SUM(dirty) FROM vector_index_state", [], |row| row
                    .get::<_, i64>(
                    0
                ),)
                .unwrap(),
            2
        );
    }

    #[test]
    fn increasing_dimensions_invalidates_vectors_and_marks_media_pending() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(directory.path().join("grow.sqlite3")).unwrap();
        insert_ready_vector_fixture(&database, 768);

        let change = database.set_embedding_dimensions(1_536).unwrap();
        assert!(change.reindex_required);
        assert_eq!(change.previous_dimensions, 768);
        assert_eq!(database.embedding_dimensions(), 1_536);

        let connection = database.connect().unwrap();
        assert_eq!(
            connection
                .query_row("SELECT COUNT(*) FROM content_vectors", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            connection
                .query_row("SELECT index_status FROM media_items", [], |row| row
                    .get::<_, String>(0))
                .unwrap(),
            "pending"
        );
    }

    #[test]
    fn decreasing_dimensions_preserves_matryoshka_prefixes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("shrink.sqlite3");
        let database = Database::open(path.clone()).unwrap();
        database.set_embedding_dimensions(1_536).unwrap();
        let original = insert_ready_vector_fixture(&database, 1_536);

        let change = database.set_embedding_dimensions(768).unwrap();
        assert!(!change.reindex_required);
        let connection = database.connect().unwrap();
        let stored: Vec<u8> = connection
            .query_row("SELECT embedding FROM content_vectors", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(stored, original[..768 * 4]);
        assert_eq!(
            connection
                .query_row("SELECT dimensions FROM embeddings LIMIT 1", [], |row| {
                    row.get::<_, usize>(0)
                })
                .unwrap(),
            768
        );
        assert_eq!(
            connection
                .query_row("SELECT index_status FROM media_items", [], |row| row
                    .get::<_, String>(0))
                .unwrap(),
            "ready"
        );
        drop(connection);
        drop(database);
        assert_eq!(Database::open(path).unwrap().embedding_dimensions(), 768);
    }

    fn insert_ready_vector_fixture(database: &Database, dimensions: usize) -> Vec<u8> {
        let connection = database.connect().unwrap();
        connection
            .execute(
                "INSERT INTO sources(id, name, root_path, created_at)
                 VALUES ('source', 'Media', 'C:/Media', CURRENT_TIMESTAMP)",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO media_items(
                    id, source_id, relative_path, filename, mime_type, media_type,
                    source_format, visual_kind, frame_count, file_size, modified_at,
                    content_hash, index_status, created_at, updated_at
                 ) VALUES (
                    'media', 'source', 'photo.jpg', 'photo.jpg', 'image/jpeg', 'image',
                    'jpeg', 'still', 1, 10, CURRENT_TIMESTAMP,
                    'hash', 'ready', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP
                 )",
                [],
            )
            .unwrap();
        let row_id: i64 = connection
            .query_row("SELECT row_id FROM media_items", [], |row| row.get(0))
            .unwrap();
        let bytes = (0..dimensions)
            .flat_map(|index| (index as f32).to_le_bytes())
            .collect::<Vec<_>>();
        for (table, kind) in [
            ("content_vectors", "content"),
            ("metadata_vectors", "metadata"),
        ] {
            connection
                .execute(
                    "INSERT INTO embedding_units(
                        id, media_row_id, kind, representation, source_role, modality, scope,
                        ordinal, input_hash, transform, strategy_version, status, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, 'original', ?5, 'whole_file', 0,
                        'hash', 'original', 1, 'ready', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
                    params![
                        format!("unit-{kind}"), row_id,
                        kind,
                        if kind == "content" { "visual" } else { "file_metadata" },
                        if kind == "content" { "image" } else { "text" },
                    ],
                )
                .unwrap();
            let unit_row_id: i64 = connection
                .query_row(
                    "SELECT row_id FROM embedding_units WHERE media_row_id = ?1 AND kind = ?2",
                    params![row_id, kind],
                    |row| row.get(0),
                )
                .unwrap();
            connection.execute(
                "INSERT INTO embeddings(id, unit_row_id, model, dimensions, prompt_version, input_hash, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'hash', CURRENT_TIMESTAMP)",
                params![format!("embedding-{kind}"), unit_row_id, crate::config::MODEL_ID,
                    dimensions, crate::config::PROMPT_VERSION],).unwrap();
            let embedding_row_id = connection.last_insert_rowid();
            connection
                .execute(
                    &format!("INSERT INTO {table}(embedding_row_id, embedding) VALUES (?1, ?2)"),
                    params![embedding_row_id, &bytes],
                )
                .unwrap();
        }
        bytes
    }

    #[test]
    #[ignore = "allocates about 61 MB and measures the 10,000-item dual-vector target"]
    fn benchmark_10k_dual_768_sqlite_vector_search() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(directory.path().join("benchmark.sqlite3")).unwrap();
        let mut connection = database.connect().unwrap();
        connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        let insert_started = Instant::now();
        let transaction = connection.transaction().unwrap();
        {
            let mut content = transaction
                .prepare("INSERT INTO content_vectors(embedding_row_id, embedding) VALUES (?1, ?2)")
                .unwrap();
            let mut metadata = transaction
                .prepare(
                    "INSERT INTO metadata_vectors(embedding_row_id, embedding) VALUES (?1, ?2)",
                )
                .unwrap();
            for row_id in 1_i64..=10_000 {
                let mut vector = vec![0.0_f32; EMBEDDING_DIMENSIONS];
                vector[row_id as usize % EMBEDDING_DIMENSIONS] = 1.0;
                let bytes = vector
                    .iter()
                    .flat_map(|value| value.to_le_bytes())
                    .collect::<Vec<_>>();
                content.execute(params![row_id, &bytes]).unwrap();
                metadata.execute(params![row_id, &bytes]).unwrap();
            }
        }
        transaction.commit().unwrap();
        let insert_elapsed = insert_started.elapsed();

        let quantize_started = Instant::now();
        for table in ["content_vectors", "metadata_vectors"] {
            let count: i64 = connection
                .query_row(
                    "SELECT vector_quantize(?1, 'embedding', 'qtype=TURBO,qbits=4')",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 10_000);
            connection
                .query_row(
                    "SELECT vector_quantize_preload(?1, 'embedding')",
                    [table],
                    |_| Ok(()),
                )
                .unwrap();
        }
        let quantize_elapsed = quantize_started.elapsed();

        let mut query = vec![0.0_f32; EMBEDDING_DIMENSIONS];
        query[1] = 1.0;
        let query_bytes = query
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<_>>();
        let search_started = Instant::now();
        for table in ["content_vectors", "metadata_vectors"] {
            let sql =
                format!("SELECT rowid FROM vector_quantize_scan('{table}', 'embedding', ?1, 50)");
            let mut statement = connection.prepare(&sql).unwrap();
            let rows = statement
                .query_map([&query_bytes], |row| row.get::<_, i64>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(rows.len(), 50);
        }
        let search_elapsed = search_started.elapsed();
        let approximate_vector_bytes = 20_000_usize * EMBEDDING_DIMENSIONS * 4;
        eprintln!(
            "insert={insert_elapsed:?} quantize={quantize_elapsed:?} \
             search={search_elapsed:?} vector_bytes={approximate_vector_bytes}"
        );
        assert!(search_elapsed < std::time::Duration::from_millis(250));
    }
}
