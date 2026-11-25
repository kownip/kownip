-- An episode keeps two stills: 'thumb' (small, for lists) and 'still' (full size, for the episode details).
CREATE TABLE images_new (
    id TEXT PRIMARY KEY,
    owner_kind TEXT NOT NULL CHECK (owner_kind IN ('movie', 'series', 'season', 'episode', 'metadata')),
    owner_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('poster', 'backdrop', 'thumb', 'logo', 'still')),
    file_path TEXT NOT NULL,
    source_url TEXT,
    created_at BIGINT NOT NULL
);
INSERT INTO images_new (id, owner_kind, owner_id, kind, file_path, source_url, created_at)
    SELECT id, owner_kind, owner_id, kind, file_path, source_url, created_at FROM images;
DROP TABLE images;
ALTER TABLE images_new RENAME TO images;
CREATE INDEX images_owner ON images (owner_kind, owner_id, kind);
