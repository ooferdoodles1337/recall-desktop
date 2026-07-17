CREATE TABLE api_usage_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_key TEXT NOT NULL UNIQUE,
    model TEXT NOT NULL,
    request_kind TEXT NOT NULL,
    billing_mode TEXT NOT NULL CHECK (billing_mode IN ('standard', 'batch')),
    request_count INTEGER NOT NULL CHECK (request_count > 0),
    text_tokens INTEGER NOT NULL DEFAULT 0 CHECK (text_tokens >= 0),
    image_tokens INTEGER NOT NULL DEFAULT 0 CHECK (image_tokens >= 0),
    audio_tokens INTEGER NOT NULL DEFAULT 0 CHECK (audio_tokens >= 0),
    video_tokens INTEGER NOT NULL DEFAULT 0 CHECK (video_tokens >= 0),
    other_tokens INTEGER NOT NULL DEFAULT 0 CHECK (other_tokens >= 0),
    created_at TEXT NOT NULL
);

CREATE INDEX idx_api_usage_created_at ON api_usage_events(created_at);
