-- PAR2 repair of on-demand Usenet files.
--
-- The data files of a built-in Usenet download (every NZB file that is not a
-- PAR2 volume), kept at import so a repair can read the whole PAR2 set.
-- `segments` is JSON like usenet_par2_volumes.segments (`size` is null).
CREATE TABLE usenet_data_files (
    download_id TEXT NOT NULL REFERENCES usenet_downloads (download_id) ON DELETE CASCADE,
    file_index  INTEGER NOT NULL,
    name        TEXT NOT NULL,
    segments    TEXT NOT NULL,
    PRIMARY KEY (download_id, file_index)
);

-- One row per rebuilt article. Its decoded bytes are in the file `path`
-- (relative to <data dir>/usenet/patches). `byte_offset` is where the
-- article starts in its posted file, `file_size` that file's size. A read
-- of the article gets these bytes instead of the provider's.
CREATE TABLE usenet_patches (
    job_id      TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    path        TEXT NOT NULL,
    byte_offset BIGINT NOT NULL,
    length      BIGINT NOT NULL,
    file_size   BIGINT NOT NULL,
    created_at  BIGINT NOT NULL,
    PRIMARY KEY (job_id, message_id)
);
