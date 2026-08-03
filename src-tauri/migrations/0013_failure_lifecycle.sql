ALTER TABLE index_failures ADD COLUMN diagnostic_code TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE index_failures ADD COLUMN file_size INTEGER;
ALTER TABLE index_failures ADD COLUMN modified_at TEXT;
ALTER TABLE index_failures ADD COLUMN content_hash TEXT;
ALTER TABLE index_failures ADD COLUMN resolved_at TEXT;
ALTER TABLE index_failures ADD COLUMN resolution TEXT;
ALTER TABLE index_failures ADD COLUMN retry_requested_at TEXT;

UPDATE index_failures
   SET category = 'unreadable_file',
       diagnostic_code = 'empty_file',
       retryable = 0,
       file_size = 0,
       modified_at = (
           SELECT media.modified_at FROM media_items media
            WHERE media.id = index_failures.media_id
       ),
       content_hash = (
           SELECT media.content_hash FROM media_items media
            WHERE media.id = index_failures.media_id
       ),
       error = 'File is empty (0 bytes)'
 WHERE media_id IN (SELECT id FROM media_items WHERE file_size = 0);

UPDATE index_failures
   SET file_size = (
           SELECT media.file_size FROM media_items media
            WHERE media.id = index_failures.media_id
       ),
       modified_at = (
           SELECT media.modified_at FROM media_items media
            WHERE media.id = index_failures.media_id
       ),
       content_hash = (
           SELECT media.content_hash FROM media_items media
            WHERE media.id = index_failures.media_id
       )
 WHERE media_id IS NOT NULL AND file_size IS NULL;

CREATE INDEX idx_failures_active
    ON index_failures(resolved_at, source_id, category, stage, last_seen_at DESC);
