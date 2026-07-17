CREATE TABLE embedding_batch_jobs (
    id TEXT PRIMARY KEY,
    provider_job_name TEXT UNIQUE,
    display_name TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('inline', 'jsonl')),
    state TEXT NOT NULL CHECK (state IN (
        'preparing', 'submitting', 'submitted', 'running', 'succeeded',
        'failed', 'canceled', 'expired', 'importing', 'completed', 'uncertain'
    )),
    model TEXT NOT NULL,
    dimensions INTEGER NOT NULL CHECK (dimensions IN (768, 1536, 3072)),
    prompt_version INTEGER NOT NULL,
    strategy_version INTEGER NOT NULL,
    request_count INTEGER NOT NULL CHECK (request_count > 0),
    request_fingerprint TEXT NOT NULL UNIQUE,
    input_file_name TEXT,
    output_file_name TEXT,
    last_error TEXT,
    created_at TEXT NOT NULL,
    submitted_at TEXT,
    updated_at TEXT NOT NULL,
    completed_at TEXT
);

CREATE TABLE embedding_batch_items (
    job_id TEXT NOT NULL REFERENCES embedding_batch_jobs(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    embedding_unit_row_id INTEGER REFERENCES embedding_units(row_id) ON DELETE SET NULL,
    request_key TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('content', 'metadata')),
    input_hash TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('queued', 'succeeded', 'failed', 'imported', 'stale')),
    last_error TEXT,
    PRIMARY KEY(job_id, ordinal),
    UNIQUE(job_id, request_key),
    UNIQUE(job_id, embedding_unit_row_id)
);

CREATE INDEX idx_embedding_batch_jobs_state ON embedding_batch_jobs(state, updated_at);
CREATE INDEX idx_embedding_batch_items_unit ON embedding_batch_items(embedding_unit_row_id);
