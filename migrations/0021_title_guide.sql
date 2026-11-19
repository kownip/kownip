-- The provider's guide of a series (every season and episode it lists, owned
-- or not) lives in titles_metadata, as season and episode rows under the
-- series row, in the provider namespace "<provider>:guide".
ALTER TABLE titles_metadata ADD COLUMN absolute_number INTEGER;

-- A title someone wants (a request) that no library holds yet. Such a row is
-- kept by the sweep, and gets its guide and thumbnails like a library title.
ALTER TABLE titles_metadata ADD COLUMN wanted BOOLEAN NOT NULL DEFAULT FALSE;

-- A downloaded image can belong to a titles_metadata row (a guide episode's
-- still) as well as to a library item.
CREATE TABLE images_new (
    id TEXT PRIMARY KEY,
    owner_kind TEXT NOT NULL CHECK (owner_kind IN ('movie', 'series', 'season', 'episode', 'metadata')),
    owner_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('poster', 'backdrop', 'thumb', 'logo')),
    file_path TEXT NOT NULL,
    source_url TEXT,
    created_at BIGINT NOT NULL
);
INSERT INTO images_new (id, owner_kind, owner_id, kind, file_path, source_url, created_at)
    SELECT id, owner_kind, owner_id, kind, file_path, source_url, created_at FROM images;
DROP TABLE images;
ALTER TABLE images_new RENAME TO images;
CREATE INDEX images_owner ON images (owner_kind, owner_id, kind);
