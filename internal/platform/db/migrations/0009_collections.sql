-- Collections (KOW request 18). A collection is a provider's grouping of
-- movies, such as a film series. One row per library and provider id, so a
-- collection never spans libraries. Movies point at it through collection_id;
-- collection_name stays as the provider's bare name. No foreign keys beyond
-- the library, as with the other owner tables.
CREATE TABLE collections (
	id          TEXT PRIMARY KEY,
	library_id  TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
	provider    TEXT NOT NULL,
	provider_id TEXT NOT NULL,
	name        TEXT NOT NULL,
	overview    TEXT,
	poster_url  TEXT,
	backdrop_url TEXT,
	created_at  BIGINT NOT NULL,
	UNIQUE (library_id, provider, provider_id)
);
CREATE INDEX collections_library_name ON collections (library_id, name, id);

ALTER TABLE movies ADD COLUMN collection_id TEXT REFERENCES collections (id) ON DELETE SET NULL;
CREATE INDEX movies_collection ON movies (collection_id, release_date);
