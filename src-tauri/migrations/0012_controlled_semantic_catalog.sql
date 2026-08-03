ALTER TABLE sources ADD COLUMN watch_active INTEGER NOT NULL DEFAULT 0 CHECK(watch_active IN (0, 1));
ALTER TABLE sources ADD COLUMN indexing_paused INTEGER NOT NULL DEFAULT 0 CHECK(indexing_paused IN (0, 1));
ALTER TABLE sources ADD COLUMN indexing_priority INTEGER NOT NULL DEFAULT 0;

ALTER TABLE media_items ADD COLUMN in_scope INTEGER NOT NULL DEFAULT 1 CHECK(in_scope IN (0, 1));
ALTER TABLE media_items ADD COLUMN user_note TEXT NOT NULL DEFAULT '';
ALTER TABLE media_items ADD COLUMN note_revision INTEGER NOT NULL DEFAULT 0;
ALTER TABLE media_items ADD COLUMN note_updated_at TEXT;
ALTER TABLE media_items ADD COLUMN note_embedding_state TEXT NOT NULL DEFAULT 'current'
    CHECK(note_embedding_state IN ('current', 'pending', 'embedding', 'failed'));

CREATE INDEX idx_media_scope ON media_items(in_scope, availability);

CREATE TABLE source_index_rules (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    relative_folder TEXT NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('include', 'exclude')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(source_id, relative_folder, action)
);
CREATE INDEX idx_source_rules_source ON source_index_rules(source_id);

CREATE TABLE folder_groups (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL COLLATE NOCASE UNIQUE,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE folder_group_folders (
    group_id TEXT NOT NULL REFERENCES folder_groups(id) ON DELETE CASCADE,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    relative_folder TEXT NOT NULL,
    PRIMARY KEY(group_id, source_id, relative_folder)
);
CREATE INDEX idx_group_folders_source ON folder_group_folders(source_id);

CREATE TABLE indexing_jobs (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    reason TEXT NOT NULL CHECK(reason IN ('manual', 'watcher', 'reconciliation', 'note', 'retry')),
    priority INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK(status IN ('queued', 'running', 'paused', 'completed', 'failed', 'canceled')),
    follow_up_requested INTEGER NOT NULL DEFAULT 0 CHECK(follow_up_requested IN (0, 1)),
    created_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,
    error TEXT
);
CREATE INDEX idx_indexing_jobs_queue ON indexing_jobs(status, priority DESC, created_at);
CREATE UNIQUE INDEX idx_indexing_jobs_one_active_source
    ON indexing_jobs(source_id) WHERE status IN ('queued', 'running', 'paused');

CREATE TABLE indexing_work_items (
    id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES indexing_jobs(id) ON DELETE CASCADE,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    media_id TEXT REFERENCES media_items(id) ON DELETE SET NULL,
    lane TEXT NOT NULL CHECK(lane IN ('local', 'embedding')),
    stage TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('queued', 'active', 'completed', 'skipped', 'failed', 'canceled')),
    relative_path TEXT,
    failure_category TEXT,
    error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX idx_work_items_lane ON indexing_work_items(lane, status, created_at);

CREATE TABLE index_failures (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    media_id TEXT REFERENCES media_items(id) ON DELETE SET NULL,
    relative_path TEXT,
    stage TEXT NOT NULL,
    category TEXT NOT NULL CHECK(category IN (
        'runtime', 'filesystem', 'provider', 'unsupported_format', 'unreadable_file'
    )),
    retryable INTEGER NOT NULL CHECK(retryable IN (0, 1)),
    occurrence_count INTEGER NOT NULL DEFAULT 1,
    first_seen_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    error TEXT NOT NULL
);
CREATE INDEX idx_failures_filters ON index_failures(source_id, category, stage);

INSERT OR IGNORE INTO app_settings(key, value, updated_at) VALUES
    ('local_lane_paused', 'false', CURRENT_TIMESTAMP),
    ('embedding_lane_paused', 'false', CURRENT_TIMESTAMP);
