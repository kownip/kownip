-- Cast and crew photos. A person's profile now holds the provider's absolute
-- source URL; rows written before this hold TMDB's bare path.
ALTER TABLE people RENAME COLUMN profile_path TO profile_url;

-- A person (owner 'person', the people.id) keeps one 'profile' photo.
CREATE TABLE images_new (
    id TEXT PRIMARY KEY,
    owner_kind TEXT NOT NULL CHECK (owner_kind IN ('movie', 'series', 'season', 'episode', 'metadata', 'person')),
    owner_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('poster', 'backdrop', 'thumb', 'logo', 'still', 'profile')),
    file_path TEXT NOT NULL,
    source_url TEXT,
    created_at BIGINT NOT NULL,
    last_viewed_at BIGINT,
    size_bytes BIGINT
);
INSERT INTO images_new (id, owner_kind, owner_id, kind, file_path, source_url, created_at, last_viewed_at, size_bytes)
    SELECT id, owner_kind, owner_id, kind, file_path, source_url, created_at, last_viewed_at, size_bytes FROM images;
DROP TABLE images;
ALTER TABLE images_new RENAME TO images;
CREATE INDEX images_owner ON images (owner_kind, owner_id, kind);

-- Every library refreshes its metadata once, so the stored paths become URLs
-- and the photos are downloaded.
INSERT INTO credits_backfill_pending (library_id)
SELECT id FROM libraries
WHERE id NOT IN (SELECT library_id FROM credits_backfill_pending);
