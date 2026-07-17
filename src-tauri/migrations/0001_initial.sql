PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

INSERT INTO app_settings(key, value, updated_at)
VALUES ('embedding_dimensions', '768', CURRENT_TIMESTAMP);

CREATE TABLE IF NOT EXISTS sources (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    root_path TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL,
    last_scanned_at TEXT
);

CREATE TABLE IF NOT EXISTS media_items (
    row_id INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    media_type TEXT NOT NULL CHECK (media_type IN ('image', 'video')),
    source_format TEXT NOT NULL,
    visual_kind TEXT NOT NULL CHECK (visual_kind IN ('unknown', 'still', 'animation', 'video')),
    frame_count INTEGER CHECK (frame_count IS NULL OR frame_count > 0),
    file_size INTEGER NOT NULL,
    modified_at TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    captured_at TEXT,
    width INTEGER,
    height INTEGER,
    duration_seconds REAL,
    camera TEXT,
    latitude REAL,
    longitude REAL,
    thumbnail_path TEXT,
    preview_path TEXT,
    embedding_mime_type TEXT,
    embedding_transform TEXT NOT NULL DEFAULT 'unknown' CHECK (
        embedding_transform IN (
            'unknown', 'original', 'still_image_transcode', 'animation_transcode',
            'video_transcode', 'video_clip'
        )
    ),
    embedding_duration_seconds REAL CHECK (
        embedding_duration_seconds IS NULL OR embedding_duration_seconds >= 0
    ),
    embedding_truncated INTEGER NOT NULL DEFAULT 0 CHECK (embedding_truncated IN (0, 1)),
    index_status TEXT NOT NULL,
    index_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK (
        (media_type = 'video' AND visual_kind IN ('unknown', 'video')) OR
        (media_type = 'image' AND visual_kind IN ('unknown', 'still', 'animation'))
    ),
    UNIQUE(source_id, relative_path)
);

CREATE INDEX IF NOT EXISTS idx_media_source ON media_items(source_id);
CREATE INDEX IF NOT EXISTS idx_media_captured ON media_items(captured_at);
CREATE INDEX IF NOT EXISTS idx_media_status ON media_items(index_status);
CREATE INDEX IF NOT EXISTS idx_media_hash ON media_items(content_hash);
CREATE INDEX IF NOT EXISTS idx_media_visual_kind ON media_items(visual_kind);
CREATE INDEX IF NOT EXISTS idx_media_source_format ON media_items(source_format);

CREATE TABLE IF NOT EXISTS embedding_metadata (
    media_row_id INTEGER NOT NULL REFERENCES media_items(row_id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('content', 'metadata')),
    model TEXT NOT NULL,
    dimensions INTEGER NOT NULL CHECK (dimensions IN (768, 1536, 3072)),
    prompt_version INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY(media_row_id, kind)
);

CREATE TABLE IF NOT EXISTS content_vectors (
    media_row_id INTEGER PRIMARY KEY REFERENCES media_items(row_id) ON DELETE CASCADE,
    embedding BLOB NOT NULL CHECK(length(embedding) = 3072)
);

CREATE TABLE IF NOT EXISTS metadata_vectors (
    media_row_id INTEGER PRIMARY KEY REFERENCES media_items(row_id) ON DELETE CASCADE,
    embedding BLOB NOT NULL CHECK(length(embedding) = 3072)
);

CREATE TABLE IF NOT EXISTS vector_index_state (
    kind TEXT PRIMARY KEY CHECK(kind IN ('content', 'metadata')),
    dirty INTEGER NOT NULL DEFAULT 1 CHECK(dirty IN (0, 1)),
    updated_at TEXT NOT NULL
);

INSERT INTO vector_index_state(kind, dirty, updated_at) VALUES
    ('content', 1, CURRENT_TIMESTAMP),
    ('metadata', 1, CURRENT_TIMESTAMP);

CREATE TABLE IF NOT EXISTS operations (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    source_id TEXT REFERENCES sources(id) ON DELETE SET NULL,
    status TEXT NOT NULL,
    total_items INTEGER NOT NULL DEFAULT 0,
    completed_items INTEGER NOT NULL DEFAULT 0,
    failed_items INTEGER NOT NULL DEFAULT 0,
    current_path TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    error TEXT
);

CREATE INDEX IF NOT EXISTS idx_operations_started ON operations(started_at DESC);
CREATE UNIQUE INDEX IF NOT EXISTS idx_operations_one_running_source
    ON operations(source_id) WHERE status = 'running';
