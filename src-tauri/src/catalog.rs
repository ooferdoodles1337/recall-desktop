//! SQLite-backed catalog of media items and their embedding vectors.
//!
//! Embeddings are stored as a little-endian `f32` BLOB. This keeps the schema
//! trivial; when the catalog outgrows brute-force search, swap the BLOB column
//! for a dedicated vector index without touching the rest of the app.

use std::path::Path;

use rusqlite::Connection;
use serde::Serialize;

use crate::error::Result;

#[derive(Debug, Clone, Serialize)]
pub struct MediaItem {
    pub id: i64,
    pub path: String,
    pub kind: String,
    pub created_at: Option<i64>,
    pub annotation: Option<String>,
}

pub struct Catalog {
    conn: Connection,
}

impl Catalog {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        // WAL + NORMAL is the standard fast-and-safe-enough config for a local
        // desktop app with a single writer.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let catalog = Self { conn };
        catalog.migrate()?;
        Ok(catalog)
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS media (
                id          INTEGER PRIMARY KEY,
                path        TEXT NOT NULL UNIQUE,
                kind        TEXT NOT NULL,
                created_at  INTEGER,
                annotation  TEXT,
                embedding   BLOB,
                indexed_at  INTEGER NOT NULL DEFAULT (unixepoch())
            );
            CREATE INDEX IF NOT EXISTS idx_media_kind ON media(kind);",
        )?;
        Ok(())
    }

    /// Insert a media row (or refresh its metadata), returning its row id.
    pub fn upsert(&self, path: &str, kind: &str, created_at: Option<i64>) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO media (path, kind, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET
                kind = excluded.kind,
                created_at = excluded.created_at",
            rusqlite::params![path, kind, created_at],
        )?;
        // last_insert_rowid is correct for the INSERT path; for the conflict
        // path we look it up so callers always get a usable id.
        self.conn
            .query_row(
                "SELECT id FROM media WHERE path = ?1",
                rusqlite::params![path],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn set_embedding(&self, id: i64, embedding: &[f32]) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET embedding = ?1 WHERE id = ?2",
            rusqlite::params![embedding_to_bytes(embedding), id],
        )?;
        Ok(())
    }

    pub fn set_annotation(&self, id: i64, annotation: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET annotation = ?1 WHERE id = ?2",
            rusqlite::params![annotation, id],
        )?;
        Ok(())
    }

    /// All `(id, vector)` pairs that have an embedding, for similarity search.
    pub fn embeddings(&self) -> Result<Vec<(i64, Vec<f32>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, embedding FROM media WHERE embedding IS NOT NULL")?;
        let rows = stmt.query_map([], |row| {
            let id: i64 = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            Ok((id, bytes_to_embedding(&blob)))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    pub fn get(&self, id: i64) -> Result<Option<MediaItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, path, kind, created_at, annotation FROM media WHERE id = ?1",
        )?;
        let mut rows = stmt.query(rusqlite::params![id])?;
        match rows.next()? {
            Some(row) => Ok(Some(MediaItem {
                id: row.get(0)?,
                path: row.get(1)?,
                kind: row.get(2)?,
                created_at: row.get(3)?,
                annotation: row.get(4)?,
            })),
            None => Ok(None),
        }
    }

    pub fn count(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM media", [], |row| row.get(0))
            .map_err(Into::into)
    }
}

fn embedding_to_bytes(v: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(v.len() * 4);
    for &x in v {
        bytes.extend_from_slice(&x.to_le_bytes());
    }
    bytes
}

fn bytes_to_embedding(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}
