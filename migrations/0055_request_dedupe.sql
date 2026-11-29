-- One open request per title, library and season (a film: per title and
-- library; a series request with no season, which stands for every season
-- until it is split, counts as season -1). Open is pending, wanted or
-- grabbed.
--
-- First the newer duplicates are cancelled: of each group of open requests
-- with the same key the oldest stays open (by created_at, then id), the
-- others become `cancelled` with the reason `duplicate`. The oldest of a
-- group is never cancelled, so every newer row always has an open witness.
UPDATE requests SET state = 'cancelled', reason = 'duplicate'
WHERE state IN ('pending', 'wanted', 'grabbed')
  AND EXISTS (
    SELECT 1 FROM requests older
    WHERE older.metadata_id = requests.metadata_id
      AND older.library_id = requests.library_id
      AND COALESCE(older.season, -1) = COALESCE(requests.season, -1)
      AND older.state IN ('pending', 'wanted', 'grabbed')
      AND (older.created_at < requests.created_at
           OR (older.created_at = requests.created_at AND older.id < requests.id))
  );

CREATE UNIQUE INDEX requests_open_unique
    ON requests (metadata_id, library_id, (COALESCE(season, -1)))
    WHERE state IN ('pending', 'wanted', 'grabbed');
