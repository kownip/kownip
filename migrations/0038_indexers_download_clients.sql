-- Indexers (Newznab and Torznab feeds). `body` is the indexer's settings as
-- JSON (kind, base URL, categories, priority, ...). `name_key` is the
-- lower-case name: it is unique. `secret` is the API key; the API never shows
-- it. `caps` is the JSON of the last successful caps answer, NULL before one.
CREATE TABLE indexers (
    id TEXT PRIMARY KEY,
    name_key TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    secret TEXT NOT NULL,
    caps TEXT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);

-- Download clients (SABnzbd, qBittorrent, ...). Same layout as `indexers`:
-- `secret` is the API key or password.
CREATE TABLE download_clients (
    id TEXT PRIMARY KEY,
    name_key TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    secret TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);

-- Remote path mappings: on `host`, the client's `remote_path` is moss's
-- `local_path`. `match_key` is the lower-case host and the remote path
-- without a trailing separator: it is unique.
CREATE TABLE remote_path_mappings (
    id TEXT PRIMARY KEY,
    match_key TEXT NOT NULL UNIQUE,
    host TEXT NOT NULL,
    remote_path TEXT NOT NULL,
    local_path TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
