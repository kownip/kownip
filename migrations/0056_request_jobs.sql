-- A request's search runs as a scheduler job (`job_id` is the last one),
-- a request holds many grabs (`grabs.request_id`), and a request whose
-- download failed for a reason that may pass (the Usenet provider was
-- unavailable) is searched again at `retry_at`, after `retry_count` such
-- failures in a row.
ALTER TABLE requests ADD COLUMN job_id TEXT;
ALTER TABLE requests ADD COLUMN retry_at BIGINT;
ALTER TABLE requests ADD COLUMN retry_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE grabs ADD COLUMN request_id TEXT;
CREATE INDEX grabs_request ON grabs (request_id);

-- The grabs requests already point to belong to them (the oldest request
-- when two point to one grab).
UPDATE grabs SET request_id = (
    SELECT r.id FROM requests r WHERE r.grab_id = grabs.id
    ORDER BY r.created_at, r.id LIMIT 1
)
WHERE request_id IS NULL
  AND EXISTS (SELECT 1 FROM requests r WHERE r.grab_id = grabs.id);
