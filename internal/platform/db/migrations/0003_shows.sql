-- Shows: series, seasons and episodes. These mirror the movie columns that
-- apply, so metadata refreshes and browse work the same way.
-- Portable between SQLite and Postgres: UUIDs as TEXT, times as epoch
-- milliseconds, JSON stored as TEXT.

CREATE TABLE series (
	id                   TEXT PRIMARY KEY,
	library_id           TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
	title                TEXT NOT NULL,
	sort_title           TEXT NOT NULL,
	original_title       TEXT,
	original_language    TEXT,
	year                 INTEGER,
	first_air_date       TEXT, -- ISO date
	status               TEXT,
	overview             TEXT,
	tagline              TEXT,
	homepage             TEXT,
	content_rating       TEXT,
	ratings              TEXT, -- JSON [{source, value, votes}]; sources differ
	adult                BOOLEAN NOT NULL DEFAULT FALSE,
	genres               TEXT, -- JSON arrays: display only until browse needs them
	keywords             TEXT,
	production_companies TEXT,
	production_countries TEXT,
	spoken_languages     TEXT,
	networks             TEXT,
	match_status         TEXT NOT NULL DEFAULT 'unmatched'
	                     CHECK (match_status IN ('unmatched', 'matched', 'manual')),
	locked_fields        TEXT, -- JSON array of fields a refresh must not overwrite
	metadata_updated_at  BIGINT,
	added_at             BIGINT NOT NULL,
	updated_at           BIGINT NOT NULL
);
CREATE INDEX series_library_sort ON series (library_id, sort_title);

CREATE TABLE seasons (
	id         TEXT PRIMARY KEY,
	series_id  TEXT NOT NULL REFERENCES series (id) ON DELETE CASCADE,
	number     INTEGER NOT NULL,
	title      TEXT,
	overview   TEXT,
	air_date   TEXT, -- ISO date
	added_at   BIGINT NOT NULL,
	updated_at BIGINT NOT NULL,
	UNIQUE (series_id, number)
);

CREATE TABLE episodes (
	id                  TEXT PRIMARY KEY,
	season_id           TEXT NOT NULL REFERENCES seasons (id) ON DELETE CASCADE,
	series_id           TEXT NOT NULL REFERENCES series (id) ON DELETE CASCADE,
	number              INTEGER NOT NULL,
	absolute_number     INTEGER, -- show-wide number; NULL when unknown
	title               TEXT NOT NULL,
	overview            TEXT,
	air_date            TEXT, -- ISO date
	runtime_s           INTEGER,
	match_status        TEXT NOT NULL DEFAULT 'unmatched'
	                    CHECK (match_status IN ('unmatched', 'matched', 'manual')),
	locked_fields       TEXT, -- JSON array of fields a refresh must not overwrite
	metadata_updated_at BIGINT,
	added_at            BIGINT NOT NULL,
	updated_at          BIGINT NOT NULL,
	UNIQUE (season_id, number)
);
CREATE INDEX episodes_series ON episodes (series_id, number);
CREATE INDEX episodes_absolute ON episodes (series_id, absolute_number);

-- Raw provider payload for a series, so new columns can be filled without
-- refetching. Mirrors movie_provider_data.
CREATE TABLE series_provider_data (
	series_id  TEXT NOT NULL REFERENCES series (id) ON DELETE CASCADE,
	provider   TEXT NOT NULL,
	fetched_at BIGINT NOT NULL,
	payload    TEXT NOT NULL,
	PRIMARY KEY (series_id, provider)
);
