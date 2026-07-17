ALTER TABLE media_items ADD COLUMN source_format TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE media_items ADD COLUMN visual_kind TEXT NOT NULL DEFAULT 'unknown'
    CHECK (visual_kind IN ('unknown', 'still', 'animation', 'video'));
ALTER TABLE media_items ADD COLUMN frame_count INTEGER
    CHECK (frame_count IS NULL OR frame_count > 0);
ALTER TABLE media_items ADD COLUMN preview_path TEXT;
ALTER TABLE media_items ADD COLUMN embedding_mime_type TEXT;
ALTER TABLE media_items ADD COLUMN embedding_transform TEXT NOT NULL DEFAULT 'unknown'
    CHECK (embedding_transform IN (
        'unknown', 'original', 'still_image_transcode', 'animation_transcode',
        'video_transcode', 'video_clip'
    ));
ALTER TABLE media_items ADD COLUMN embedding_duration_seconds REAL
    CHECK (embedding_duration_seconds IS NULL OR embedding_duration_seconds >= 0);
ALTER TABLE media_items ADD COLUMN embedding_truncated INTEGER NOT NULL DEFAULT 0
    CHECK (embedding_truncated IN (0, 1));

UPDATE media_items
SET source_format = CASE lower(mime_type)
        WHEN 'image/jpeg' THEN 'jpeg'
        WHEN 'image/png' THEN 'png'
        WHEN 'image/webp' THEN 'webp'
        WHEN 'image/gif' THEN 'gif'
        WHEN 'image/heic' THEN 'heic'
        WHEN 'image/heif' THEN 'heif'
        WHEN 'image/avif' THEN 'avif'
        WHEN 'video/mp4' THEN 'mp4'
        WHEN 'video/quicktime' THEN 'mov'
        WHEN 'video/webm' THEN 'webm'
        ELSE 'unknown'
    END,
    visual_kind = CASE media_type WHEN 'video' THEN 'video' ELSE 'unknown' END,
    frame_count = CASE media_type WHEN 'video' THEN NULL ELSE 1 END;

CREATE INDEX IF NOT EXISTS idx_media_visual_kind ON media_items(visual_kind);
CREATE INDEX IF NOT EXISTS idx_media_source_format ON media_items(source_format);

CREATE TRIGGER IF NOT EXISTS trg_media_visual_kind_insert
BEFORE INSERT ON media_items
WHEN NOT (
    (NEW.media_type = 'video' AND NEW.visual_kind IN ('unknown', 'video')) OR
    (NEW.media_type = 'image' AND NEW.visual_kind IN ('unknown', 'still', 'animation'))
)
BEGIN
    SELECT RAISE(ABORT, 'media_type and visual_kind are inconsistent');
END;

CREATE TRIGGER IF NOT EXISTS trg_media_visual_kind_update
BEFORE UPDATE OF media_type, visual_kind ON media_items
WHEN NOT (
    (NEW.media_type = 'video' AND NEW.visual_kind IN ('unknown', 'video')) OR
    (NEW.media_type = 'image' AND NEW.visual_kind IN ('unknown', 'still', 'animation'))
)
BEGIN
    SELECT RAISE(ABORT, 'media_type and visual_kind are inconsistent');
END;
