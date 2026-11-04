-- Per-library updated_at (KOW request 24, caching). It moves on every change a
-- title list can show: a scan, a metadata write, a file change, a library edit
-- and an access change. Title and row responses take their ETag from the stamps
-- of the libraries the user may see, so a revalidation answers 304 without a
-- title query. Existing libraries start at their last scan, or their creation.
ALTER TABLE libraries ADD COLUMN updated_at BIGINT NOT NULL DEFAULT 0;
UPDATE libraries SET updated_at = COALESCE(last_scan_at, created_at);
