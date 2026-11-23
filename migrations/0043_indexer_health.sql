-- How each indexer is doing. `failures` counts failed calls in a row. The
-- indexer is not asked until `paused_until` (milliseconds); `pause_reason`
-- is `failing` (back-off after failures) or `limit` (the indexer said its
-- request limit is used up). `grabs_paused_until` stops only file fetches,
-- after the indexer said its download limit is used up.
CREATE TABLE indexer_status (
    indexer_id TEXT PRIMARY KEY REFERENCES indexers (id) ON DELETE CASCADE,
    failures INTEGER NOT NULL DEFAULT 0,
    paused_until BIGINT,
    pause_reason TEXT,
    grabs_paused_until BIGINT,
    last_error TEXT,
    last_failure_at BIGINT
);

-- One row per request sent to an indexer (`kind` = 'query') or file fetched
-- from it ('grab'), counted against the indexer's limits. Rows older than a
-- day are deleted as new ones are written.
CREATE TABLE indexer_hits (
    id TEXT PRIMARY KEY,
    indexer_id TEXT NOT NULL REFERENCES indexers (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    at BIGINT NOT NULL
);
CREATE INDEX indexer_hits_window ON indexer_hits (indexer_id, kind, at);

-- Search results kept for reuse. `query_key` is a hash of the query and of
-- the indexer settings that shape the answer, so a settings change misses.
-- `body` is the JSON list of items. Rows past the longest cache time (a day)
-- are deleted as new ones are written.
CREATE TABLE indexer_cache (
    indexer_id TEXT NOT NULL REFERENCES indexers (id) ON DELETE CASCADE,
    query_key TEXT NOT NULL,
    body TEXT NOT NULL,
    fetched_at BIGINT NOT NULL,
    PRIMARY KEY (indexer_id, query_key)
);
