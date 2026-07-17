CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

INSERT INTO app_settings(key, value, updated_at)
VALUES ('embedding_dimensions', '768', CURRENT_TIMESTAMP)
ON CONFLICT(key) DO NOTHING;

CREATE TABLE embedding_metadata_v7 (
    media_row_id INTEGER NOT NULL REFERENCES media_items(row_id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('content', 'metadata')),
    model TEXT NOT NULL,
    dimensions INTEGER NOT NULL CHECK (dimensions IN (768, 1536, 3072)),
    prompt_version INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY(media_row_id, kind)
);

INSERT INTO embedding_metadata_v7
SELECT * FROM embedding_metadata;

DROP TABLE embedding_metadata;
ALTER TABLE embedding_metadata_v7 RENAME TO embedding_metadata;
