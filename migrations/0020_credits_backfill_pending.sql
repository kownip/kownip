-- Repair databases that applied credits before the backfill queue was added.
CREATE TABLE IF NOT EXISTS credits_backfill_pending (library_id TEXT PRIMARY KEY REFERENCES libraries(id) ON DELETE CASCADE);
INSERT INTO credits_backfill_pending (library_id)
SELECT id FROM libraries
WHERE id NOT IN (SELECT library_id FROM credits_backfill_pending);
