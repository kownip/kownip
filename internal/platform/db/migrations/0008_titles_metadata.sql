-- Library-less metadata from remote providers (search decisions Q1a, Q18,
-- Q19; task 13.P1). One row per (provider, provider_id): the title as the
-- provider describes it, shared by every library that holds it and also
-- stored for titles no library holds (discovery rows from online search).
-- Library items link to it through metadata_id and keep their own effective
-- copy of the fields, since an admin's locked fields belong to one item.
CREATE TABLE titles_metadata (
	id                   TEXT PRIMARY KEY,
	kind                 TEXT NOT NULL CHECK (kind IN ('movie', 'series', 'season', 'episode')),
	provider             TEXT NOT NULL,
	provider_id          TEXT NOT NULL, -- episodes and seasons: "<series id>/s<n>[e<m>]"
	parent_id            TEXT REFERENCES titles_metadata (id) ON DELETE CASCADE,
	title                TEXT NOT NULL,
	original_title       TEXT,
	original_language    TEXT,
	year                 INTEGER,
	date                 TEXT, -- release, first air or air date, ISO
	runtime_s            INTEGER,
	status               TEXT,
	overview             TEXT,
	tagline              TEXT,
	homepage             TEXT,
	content_rating       TEXT,
	adult                BOOLEAN NOT NULL DEFAULT FALSE,
	genres               TEXT, -- JSON arrays
	keywords             TEXT,
	production_companies TEXT,
	production_countries TEXT,
	spoken_languages     TEXT,
	networks             TEXT,
	collection_name      TEXT,
	season_number        INTEGER,
	episode_number       INTEGER,
	poster_url           TEXT, -- the provider's image URL, for rows without local art
	popularity           DOUBLE PRECISION,
	detailed             BOOLEAN NOT NULL DEFAULT FALSE, -- filled from a details call, not a search result
	fetched_at           BIGINT NOT NULL,
	UNIQUE (provider, provider_id)
);
CREATE INDEX titles_metadata_parent ON titles_metadata (parent_id);

-- Alternative titles and translations, fetched in the same details call.
CREATE TABLE title_aliases (
	title_id TEXT NOT NULL REFERENCES titles_metadata (id) ON DELETE CASCADE,
	language TEXT NOT NULL DEFAULT '', -- ISO 639-1, set for translations
	country  TEXT NOT NULL DEFAULT '', -- ISO 3166-1, set for alternative titles
	type     TEXT NOT NULL DEFAULT '',
	text     TEXT NOT NULL
);
CREATE INDEX title_aliases_title ON title_aliases (title_id);

ALTER TABLE movies ADD COLUMN metadata_id TEXT REFERENCES titles_metadata (id) ON DELETE SET NULL;
ALTER TABLE series ADD COLUMN metadata_id TEXT REFERENCES titles_metadata (id) ON DELETE SET NULL;
ALTER TABLE seasons ADD COLUMN metadata_id TEXT REFERENCES titles_metadata (id) ON DELETE SET NULL;
ALTER TABLE episodes ADD COLUMN metadata_id TEXT REFERENCES titles_metadata (id) ON DELETE SET NULL;
CREATE INDEX movies_metadata ON movies (metadata_id);
CREATE INDEX series_metadata ON series (metadata_id);
CREATE INDEX episodes_metadata ON episodes (metadata_id);
