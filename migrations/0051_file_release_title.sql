-- The release name a video file was imported from (the grab's release
-- title). The upgrade rules score the held file by it: a renamed file
-- ("Title (2021) WEBDL-1080p.mkv", a `.kownip-stream` marker) no longer
-- carries the group and tags its custom formats match. NULL for a file no
-- import wrote; its own name is scored then.
ALTER TABLE video_files ADD COLUMN release_title TEXT;

-- Files imported before this column: take the release name of the newest
-- `imported` history row of the file (its data names the file id).
UPDATE video_files SET release_title = (
    SELECT h.source_title FROM title_history h
    WHERE h.event = 'imported' AND h.source_title IS NOT NULL
      AND h.data LIKE '%"file_id":"' || video_files.id || '"%'
    ORDER BY h.created_at DESC
    LIMIT 1
)
WHERE quality_source = 'release';
