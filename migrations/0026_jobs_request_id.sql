-- The request that created the job, for error reports: a report for a
-- request finds its job without a time search. NULL for jobs moss started
-- on its own.
ALTER TABLE jobs ADD COLUMN request_id TEXT;
CREATE INDEX jobs_request ON jobs (request_id);
