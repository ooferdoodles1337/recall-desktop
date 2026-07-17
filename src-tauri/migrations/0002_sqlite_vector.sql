CREATE TABLE content_vectors_v2 (
    media_row_id INTEGER PRIMARY KEY REFERENCES media_items(row_id) ON DELETE CASCADE,
    embedding BLOB NOT NULL CHECK(length(embedding) = 12288)
);

INSERT INTO content_vectors_v2(media_row_id, embedding)
SELECT media_row_id, embedding FROM content_vectors;

DROP TABLE content_vectors;
ALTER TABLE content_vectors_v2 RENAME TO content_vectors;

CREATE TABLE metadata_vectors_v2 (
    media_row_id INTEGER PRIMARY KEY REFERENCES media_items(row_id) ON DELETE CASCADE,
    embedding BLOB NOT NULL CHECK(length(embedding) = 12288)
);

INSERT INTO metadata_vectors_v2(media_row_id, embedding)
SELECT media_row_id, embedding FROM metadata_vectors;

DROP TABLE metadata_vectors;
ALTER TABLE metadata_vectors_v2 RENAME TO metadata_vectors;

CREATE TABLE vector_index_state (
    kind TEXT PRIMARY KEY CHECK(kind IN ('content', 'metadata')),
    dirty INTEGER NOT NULL DEFAULT 1 CHECK(dirty IN (0, 1)),
    updated_at TEXT NOT NULL
);

INSERT INTO vector_index_state(kind, dirty, updated_at) VALUES
    ('content', 1, CURRENT_TIMESTAMP),
    ('metadata', 1, CURRENT_TIMESTAMP);
