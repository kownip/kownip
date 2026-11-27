-- Health checks of on-demand Usenet files (catalog files whose bytes are
-- fetched from the provider as they are read).
--
-- One row per catalog file with a Usenet stream marker. `job_id` is the
-- marker's engine job (finds the usenet_downloads row). `stream_key` is the
-- marker's version (a hash of its layout): a read that met a missing article
-- names the file by it. Times are Unix ms.
-- `state`: unknown, healthy, suspect, unhealthy or inconclusive. `misses`
-- counts checks in a row that found articles gone; `missing_count` is the
-- number of articles gone at the last check.
CREATE TABLE usenet_health (
    file_id       TEXT PRIMARY KEY REFERENCES video_files (id) ON DELETE CASCADE,
    job_id        TEXT,
    stream_key    TEXT,
    posted_at     BIGINT,
    last_check_at BIGINT,
    next_check_at BIGINT NOT NULL,
    state         TEXT NOT NULL,
    misses        INTEGER NOT NULL DEFAULT 0,
    missing_count INTEGER NOT NULL DEFAULT 0,
    last_error    TEXT,
    updated_at    BIGINT NOT NULL
);

CREATE INDEX usenet_health_next_check ON usenet_health (next_check_at);
CREATE INDEX usenet_health_stream_key ON usenet_health (stream_key);

-- The import's article check (`full` or `sample`); NULL for rows stored
-- before it was kept. A `full` import counts as the first health check.
ALTER TABLE usenet_downloads ADD COLUMN verify TEXT;
