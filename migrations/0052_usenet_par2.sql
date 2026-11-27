-- The PAR2 set and posted date of a built-in Usenet download, kept at import
-- while the NZB is still there. Later checks and repair use them.
--
-- The key is the engine job id (`download_id`, the grab's client item id).
-- A stream marker holds it (`job`), so a catalog file finds its row:
-- video_files -> marker file -> job -> usenet_downloads. The grab id is kept
-- too. No foreign keys: the grab and file rows can go first.
CREATE TABLE usenet_downloads (
    download_id   TEXT PRIMARY KEY,
    grab_id       TEXT,
    release_title TEXT NOT NULL,
    posted_at     BIGINT,
    created_at    BIGINT NOT NULL
);

CREATE INDEX usenet_downloads_grab ON usenet_downloads (grab_id);

-- One row per PAR2 file, in NZB order. `size` is the decoded file size
-- (NULL when its first article could not be read). `segments` is JSON:
-- [{"id": "...", "bytes": 123, "size": 100}], with `bytes` the article size
-- in the NZB and `size` the decoded size (null when not known).
CREATE TABLE usenet_par2_volumes (
    download_id  TEXT NOT NULL REFERENCES usenet_downloads (download_id) ON DELETE CASCADE,
    volume_index INTEGER NOT NULL,
    name         TEXT NOT NULL,
    size         BIGINT,
    segments     TEXT NOT NULL,
    PRIMARY KEY (download_id, volume_index)
);
