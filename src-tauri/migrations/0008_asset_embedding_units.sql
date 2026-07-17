CREATE TABLE media_items_v8 (
    row_id INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    media_type TEXT NOT NULL CHECK (media_type IN ('image', 'video', 'audio')),
    source_format TEXT NOT NULL,
    visual_kind TEXT NOT NULL CHECK (visual_kind IN ('unknown', 'still', 'animation', 'video', 'audio')),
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
            'video_transcode', 'video_clip', 'audio_transcode', 'audio_clip'
        )
    ),
    embedding_duration_seconds REAL CHECK (
        embedding_duration_seconds IS NULL OR embedding_duration_seconds >= 0
    ),
    embedding_truncated INTEGER NOT NULL DEFAULT 0 CHECK (embedding_truncated IN (0, 1)),
    title TEXT,
    artist TEXT,
    album TEXT,
    album_artist TEXT,
    genre TEXT,
    track_number INTEGER,
    disc_number INTEGER,
    year INTEGER,
    audio_codec TEXT,
    sample_rate INTEGER,
    channel_count INTEGER,
    bit_rate INTEGER,
    index_status TEXT NOT NULL,
    index_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK (
        (media_type = 'video' AND visual_kind IN ('unknown', 'video')) OR
        (media_type = 'image' AND visual_kind IN ('unknown', 'still', 'animation')) OR
        (media_type = 'audio' AND visual_kind IN ('unknown', 'audio'))
    ),
    UNIQUE(source_id, relative_path)
);

INSERT INTO media_items_v8(
    row_id, id, source_id, relative_path, filename, mime_type, media_type,
    source_format, visual_kind, frame_count, file_size, modified_at, content_hash,
    captured_at, width, height, duration_seconds, camera, latitude, longitude,
    thumbnail_path, preview_path, embedding_mime_type, embedding_transform,
    embedding_duration_seconds, embedding_truncated, index_status, index_error,
    created_at, updated_at
)
SELECT row_id, id, source_id, relative_path, filename, mime_type, media_type,
       source_format, visual_kind, frame_count, file_size, modified_at, content_hash,
       captured_at, width, height, duration_seconds, camera, latitude, longitude,
       thumbnail_path, preview_path, embedding_mime_type, embedding_transform,
       embedding_duration_seconds, embedding_truncated, index_status, index_error,
       created_at, updated_at
FROM media_items;

CREATE TABLE embedding_units_v8 (
    row_id INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    media_row_id INTEGER NOT NULL REFERENCES media_items_v8(row_id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('content', 'metadata')),
    representation TEXT NOT NULL CHECK (
        representation IN ('visual', 'audio', 'file_metadata', 'transcript', 'ocr')
    ),
    source_role TEXT NOT NULL CHECK (source_role IN ('original', 'extracted_video_audio')),
    modality TEXT NOT NULL CHECK (modality IN ('image', 'video', 'audio', 'text', 'document')),
    scope TEXT NOT NULL CHECK (scope IN ('whole_file', 'temporal', 'page', 'region')),
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    start_ms INTEGER CHECK (start_ms IS NULL OR start_ms >= 0),
    end_ms INTEGER CHECK (end_ms IS NULL OR end_ms >= 0),
    input_mime_type TEXT,
    input_hash TEXT NOT NULL,
    transform TEXT NOT NULL,
    strategy_version INTEGER NOT NULL,
    required INTEGER NOT NULL DEFAULT 1 CHECK(required IN (0, 1)),
    status TEXT NOT NULL CHECK (status IN ('pending', 'preparing', 'embedding', 'ready', 'failed')),
    attempt_count INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK ((start_ms IS NULL AND end_ms IS NULL) OR
           (start_ms IS NOT NULL AND end_ms IS NOT NULL AND end_ms > start_ms)),
    UNIQUE(media_row_id, kind, representation, source_role, ordinal, strategy_version)
);

INSERT INTO embedding_units_v8(
    id, media_row_id, kind, representation, source_role, modality, scope, ordinal,
    start_ms, end_ms, input_mime_type, input_hash, transform, strategy_version,
    required, status, created_at, updated_at
)
SELECT lower(hex(randomblob(16))), metadata.media_row_id, metadata.kind,
       CASE WHEN metadata.kind = 'metadata' THEN 'file_metadata' ELSE 'visual' END,
       'original',
       CASE WHEN metadata.kind = 'metadata' THEN 'text'
            WHEN media.media_type = 'video' THEN 'video' ELSE 'image' END,
       'whole_file', 0, NULL, NULL,
       CASE WHEN metadata.kind = 'metadata' THEN 'text/plain' ELSE media.embedding_mime_type END,
       media.content_hash, media.embedding_transform, 1, 1, 'ready',
       metadata.created_at, metadata.created_at
FROM embedding_metadata metadata
JOIN media_items media ON media.row_id = metadata.media_row_id;

CREATE TABLE embeddings_v8 (
    row_id INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    unit_row_id INTEGER NOT NULL UNIQUE REFERENCES embedding_units_v8(row_id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    dimensions INTEGER NOT NULL CHECK (dimensions IN (768, 1536, 3072)),
    prompt_version INTEGER NOT NULL,
    input_hash TEXT NOT NULL,
    created_at TEXT NOT NULL
);

INSERT INTO embeddings_v8(id, unit_row_id, model, dimensions, prompt_version, input_hash, created_at)
SELECT lower(hex(randomblob(16))), units.row_id, metadata.model, metadata.dimensions,
       metadata.prompt_version, units.input_hash, metadata.created_at
FROM embedding_metadata metadata
JOIN embedding_units_v8 units
  ON units.media_row_id = metadata.media_row_id AND units.kind = metadata.kind;

CREATE TABLE content_vectors_v8 (
    embedding_row_id INTEGER PRIMARY KEY REFERENCES embeddings_v8(row_id) ON DELETE CASCADE,
    embedding BLOB NOT NULL
);

INSERT INTO content_vectors_v8(embedding_row_id, embedding)
SELECT embeddings.row_id, vectors.embedding
FROM content_vectors vectors
JOIN embedding_units_v8 units
  ON units.media_row_id = vectors.media_row_id AND units.kind = 'content'
JOIN embeddings_v8 embeddings ON embeddings.unit_row_id = units.row_id;

CREATE TABLE metadata_vectors_v8 (
    embedding_row_id INTEGER PRIMARY KEY REFERENCES embeddings_v8(row_id) ON DELETE CASCADE,
    embedding BLOB NOT NULL
);

INSERT INTO metadata_vectors_v8(embedding_row_id, embedding)
SELECT embeddings.row_id, vectors.embedding
FROM metadata_vectors vectors
JOIN embedding_units_v8 units
  ON units.media_row_id = vectors.media_row_id AND units.kind = 'metadata'
JOIN embeddings_v8 embeddings ON embeddings.unit_row_id = units.row_id;

DROP TABLE content_vectors;
DROP TABLE metadata_vectors;
DROP TABLE embedding_metadata;
DROP TABLE media_items;

ALTER TABLE media_items_v8 RENAME TO media_items;
ALTER TABLE embedding_units_v8 RENAME TO embedding_units;
ALTER TABLE embeddings_v8 RENAME TO embeddings;
ALTER TABLE content_vectors_v8 RENAME TO content_vectors;
ALTER TABLE metadata_vectors_v8 RENAME TO metadata_vectors;

CREATE INDEX idx_media_source ON media_items(source_id);
CREATE INDEX idx_media_captured ON media_items(captured_at);
CREATE INDEX idx_media_status ON media_items(index_status);
CREATE INDEX idx_media_hash ON media_items(content_hash);
CREATE INDEX idx_media_visual_kind ON media_items(visual_kind);
CREATE INDEX idx_media_source_format ON media_items(source_format);
CREATE INDEX idx_embedding_units_media ON embedding_units(media_row_id);
CREATE INDEX idx_embedding_units_status ON embedding_units(status);
CREATE INDEX idx_embedding_units_locator ON embedding_units(media_row_id, start_ms, end_ms);

UPDATE vector_index_state SET dirty = 1, updated_at = CURRENT_TIMESTAMP;
