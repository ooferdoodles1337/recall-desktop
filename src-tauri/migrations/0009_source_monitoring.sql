ALTER TABLE sources ADD COLUMN availability TEXT NOT NULL DEFAULT 'online'
    CHECK (availability IN ('online', 'offline', 'degraded'));
ALTER TABLE sources ADD COLUMN last_reconciled_at TEXT;
ALTER TABLE sources ADD COLUMN last_monitor_error TEXT;
ALTER TABLE sources ADD COLUMN scan_generation INTEGER NOT NULL DEFAULT 0;

ALTER TABLE media_items ADD COLUMN availability TEXT NOT NULL DEFAULT 'available'
    CHECK (availability IN ('available', 'missing', 'unreadable', 'unsupported'));
ALTER TABLE media_items ADD COLUMN filesystem_key TEXT;
ALTER TABLE media_items ADD COLUMN last_seen_generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE media_items ADD COLUMN missing_since TEXT;
ALTER TABLE media_items ADD COLUMN content_revision INTEGER NOT NULL DEFAULT 1
    CHECK (content_revision > 0);

CREATE INDEX idx_media_availability ON media_items(availability);
CREATE INDEX idx_media_seen_generation ON media_items(source_id, last_seen_generation);
CREATE INDEX idx_media_filesystem_key ON media_items(source_id, filesystem_key)
    WHERE filesystem_key IS NOT NULL;
