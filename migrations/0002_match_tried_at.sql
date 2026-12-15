-- When a metadata lookup of an unmatched movie or series first ended without a
-- match: no provider found it, none is set up, or the lookup failed (an outage
-- or a cancel does not count). Home lists an unmatched title only once this is
-- set, so a new title waits for its first lookup.
ALTER TABLE movies ADD COLUMN match_tried_at BIGINT;
ALTER TABLE series ADD COLUMN match_tried_at BIGINT;

-- The unmatched titles a server already has stay on Home.
UPDATE movies SET match_tried_at = updated_at WHERE match_status = 'unmatched';
UPDATE series SET match_tried_at = updated_at WHERE match_status = 'unmatched';
