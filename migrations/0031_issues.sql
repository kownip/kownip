-- Errors users sent to the admin. `report` is a scrubbed snapshot of the
-- troubleshooting report, so it outlives the stored log. Deleting the user
-- keeps the issue: `reporter_id` becomes NULL and `reporter_name` stays.
-- `status` is `open` or `resolved`. Times are epoch milliseconds.
CREATE TABLE issues (
    id TEXT PRIMARY KEY,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    reporter_id TEXT REFERENCES users (id) ON DELETE SET NULL,
    reporter_name TEXT NOT NULL,
    request_id TEXT,
    job_id TEXT,
    code TEXT NOT NULL,
    status TEXT NOT NULL,
    title TEXT NOT NULL,
    note TEXT NOT NULL,
    report TEXT NOT NULL,
    resolved_at BIGINT,
    resolved_by TEXT
);
CREATE INDEX issues_status ON issues (status, id);
CREATE INDEX issues_reporter_request ON issues (reporter_id, request_id);
