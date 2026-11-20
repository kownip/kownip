-- The file naming settings: one row, the whole config as JSON (formats, colon
-- replacement, multi-episode style). No row means the defaults. Movies and
-- shows share it.
CREATE TABLE naming_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    body TEXT NOT NULL,
    updated_at BIGINT NOT NULL
);
