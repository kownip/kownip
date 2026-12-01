-- Which download engine source each on-demand file reads its bytes from.
--
-- One row per catalog file with a stream marker (`<name>.kownip-stream`).
-- `kind` is `usenet` or `torrent`. `source_key` is what the bytes depend on:
-- for `usenet` the provider key in the marker (host:port:username, never a
-- password); for `torrent` the info hash. A download client's dependents (the
-- files that would lose their source if the client went) are counted from
-- this table, so the large markers need not be read then. Rows are seeded
-- from the markers of files that have none, and dropped with their file.
-- `updated_at` is Unix ms.
CREATE TABLE stream_sources (
    file_id    TEXT PRIMARY KEY REFERENCES video_files (id) ON DELETE CASCADE,
    kind       TEXT NOT NULL CHECK (kind IN ('usenet', 'torrent')),
    source_key TEXT NOT NULL,
    updated_at BIGINT NOT NULL
);

CREATE INDEX stream_sources_kind_key ON stream_sources (kind, source_key);
