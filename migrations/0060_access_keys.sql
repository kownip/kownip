-- Access keys: long-lived, revocable credentials other apps (a .strm export,
-- WebDAV) read file bytes with. A key acts as its user for library
-- visibility. The secret is `ksk_` + base64url of 32 random bytes and is
-- never stored: `secret_sha256` is the lowercase hex SHA-256 of it (full
-- entropy, so no slow hash). HTTP Basic finds a key by it, and per-file URL
-- macs are keyed by it. A revoked key is kept (`revoked_at` set) and
-- refused. Times are Unix ms.
CREATE TABLE access_keys (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    user_id       TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    secret_sha256 TEXT NOT NULL,
    created_at    BIGINT NOT NULL,
    last_used_at  BIGINT,
    revoked_at    BIGINT
);

CREATE UNIQUE INDEX access_keys_secret ON access_keys (secret_sha256);
CREATE INDEX access_keys_user ON access_keys (user_id);

-- The file's name in its release, from the marker (`name`). The scan
-- records it with the row; the export tree takes a streamed file's
-- extension from it and never reads the marker. The rows are a cache of
-- the markers: drop them so the next seed refills them with the name.
ALTER TABLE stream_sources ADD COLUMN name TEXT;

DELETE FROM stream_sources;
