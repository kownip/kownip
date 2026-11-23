-- Releases that failed and must not be grabbed again. A torrent is matched
-- by `info_hash` when it has one, anything else by `release_title` (ignoring
-- case). `grab_id` is the grab that failed, NULL for an entry an
-- administrator added.
CREATE TABLE blocklist (
    id TEXT PRIMARY KEY,
    release_title TEXT NOT NULL,
    info_hash TEXT,
    protocol TEXT NOT NULL,
    indexer_id TEXT,
    grab_id TEXT,
    reason TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX blocklist_created ON blocklist (created_at);

-- How many polls in a row did not find the grab in its client. At 3 the
-- grab is lost.
ALTER TABLE grabs ADD COLUMN missing_polls INTEGER NOT NULL DEFAULT 0;
