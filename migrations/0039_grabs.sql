-- Releases sent to a download client. `client_id` is NULL once the client is
-- deleted; the row stays as history. `client_item_id` is the client's id for
-- the item (SABnzbd nzo_id, torrent info hash). `target` is JSON naming what
-- the release is for (a film or episodes), NULL for a grab with no title.
-- `state`: grabbed, downloading, completed, imported, failed, lost, removed.
CREATE TABLE grabs (
    id TEXT PRIMARY KEY,
    client_id TEXT REFERENCES download_clients (id) ON DELETE SET NULL,
    client_name TEXT NOT NULL,
    client_item_id TEXT NOT NULL,
    protocol TEXT NOT NULL,
    indexer_id TEXT,
    release_title TEXT NOT NULL,
    guid TEXT NOT NULL,
    info_hash TEXT,
    size BIGINT,
    quality TEXT,
    target TEXT,
    state TEXT NOT NULL,
    message TEXT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
CREATE INDEX grabs_state ON grabs (state);
CREATE INDEX grabs_created ON grabs (created_at);
