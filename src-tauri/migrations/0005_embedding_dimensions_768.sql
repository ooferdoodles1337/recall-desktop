DROP TABLE content_vectors;
CREATE TABLE content_vectors (
    media_row_id INTEGER PRIMARY KEY REFERENCES media_items(row_id) ON DELETE CASCADE,
    embedding BLOB NOT NULL CHECK(length(embedding) = 3072)
);

DROP TABLE metadata_vectors;
CREATE TABLE metadata_vectors (
    media_row_id INTEGER PRIMARY KEY REFERENCES media_items(row_id) ON DELETE CASCADE,
    embedding BLOB NOT NULL CHECK(length(embedding) = 3072)
);

DROP TABLE embedding_metadata;
CREATE TABLE embedding_metadata (
    media_row_id INTEGER NOT NULL REFERENCES media_items(row_id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('content', 'metadata')),
    model TEXT NOT NULL,
    dimensions INTEGER NOT NULL CHECK (dimensions = 768),
    prompt_version INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY(media_row_id, kind)
);

UPDATE vector_index_state
SET dirty = 1, updated_at = CURRENT_TIMESTAMP;

UPDATE media_items
SET index_status = 'pending', index_error = NULL, updated_at = CURRENT_TIMESTAMP;
