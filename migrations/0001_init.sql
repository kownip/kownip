-- Catalog schema, movies first. Series, seasons and episodes arrive in a later
-- migration; video_files and images already allow their owner kinds.
-- Portable between SQLite and Postgres: UUIDs as TEXT, times as epoch
-- milliseconds, JSON stored as TEXT.

CREATE TABLE libraries (
	id              TEXT PRIMARY KEY,
	name            TEXT NOT NULL,
	kind            TEXT NOT NULL CHECK (kind IN ('movies', 'shows')),
	storage_type    TEXT NOT NULL DEFAULT 'local',
	root_path       TEXT NOT NULL,
	scan_interval_s INTEGER NOT NULL DEFAULT 0, -- 0 = manual scans only
	last_scan_at    BIGINT,
	created_at      BIGINT NOT NULL
);

CREATE TABLE movies (
	id                  TEXT PRIMARY KEY,
	library_id          TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
	title               TEXT NOT NULL,
	sort_title          TEXT NOT NULL,
	original_title      TEXT,
	original_language   TEXT,
	year                INTEGER,
	release_date        TEXT, -- ISO date
	runtime_s           INTEGER,
	status              TEXT,
	overview            TEXT,
	tagline             TEXT,
	homepage            TEXT,
	content_rating      TEXT,
	ratings             TEXT, -- JSON [{source, value, votes}]; sources differ
	adult              BOOLEAN NOT NULL DEFAULT FALSE,
	genres              TEXT, -- JSON arrays: display only until browse needs them
	production_companies TEXT,
	production_countries TEXT,
	spoken_languages    TEXT,
	keywords            TEXT,
	collection_name     TEXT,
	match_status       TEXT NOT NULL DEFAULT 'unmatched'
	                    CHECK (match_status IN ('unmatched', 'matched', 'manual')),
	locked_fields       TEXT, -- JSON array of fields a refresh must not overwrite
	metadata_updated_at BIGINT,
	added_at            BIGINT NOT NULL,
	updated_at          BIGINT NOT NULL
);
CREATE INDEX movies_library_sort ON movies (library_id, sort_title);

-- Ids of an item in external metadata sources (tmdb, imdb, tvdb, ...), so
-- adding a provider needs no migration. owner_id has no foreign key.
CREATE TABLE external_ids (
	owner_kind  TEXT NOT NULL CHECK (owner_kind IN ('movie', 'series', 'season', 'episode')),
	owner_id    TEXT NOT NULL,
	provider    TEXT NOT NULL,
	external_id TEXT NOT NULL,
	PRIMARY KEY (owner_kind, owner_id, provider)
);
CREATE INDEX external_ids_lookup ON external_ids (provider, external_id);

-- Raw provider payload, so new columns can be filled without refetching.
CREATE TABLE movie_provider_data (
	movie_id   TEXT NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
	provider   TEXT NOT NULL,
	fetched_at BIGINT NOT NULL,
	payload    TEXT NOT NULL,
	PRIMARY KEY (movie_id, provider)
);

-- One row per file on disk. id is the id handed to vod. owner_id points at
-- movies.id or episodes.id; there is no foreign key, so delete files in the
-- same transaction as their owner.
CREATE TABLE video_files (
	id          TEXT PRIMARY KEY,
	owner_kind  TEXT NOT NULL CHECK (owner_kind IN ('movie', 'episode')),
	owner_id    TEXT NOT NULL,
	library_id  TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
	rel_path    TEXT NOT NULL, -- relative to the library root
	size        BIGINT NOT NULL,
	mtime_ms    BIGINT NOT NULL,
	version     TEXT NOT NULL, -- vodengine File.Version(); re-probe when it changes
	edition     TEXT,
	container   TEXT,
	duration_ms BIGINT,
	media_info  TEXT, -- full vodengine.MediaInfo JSON
	probed_at   BIGINT,
	added_at    BIGINT NOT NULL,
	removed_at  BIGINT, -- soft delete, so a returning file is recognised
	UNIQUE (library_id, rel_path)
);
CREATE INDEX video_files_owner ON video_files (owner_kind, owner_id);

-- Queryable copy of MediaInfo.Tracks.
CREATE TABLE tracks (
	id            TEXT PRIMARY KEY,
	video_file_id TEXT NOT NULL REFERENCES video_files (id) ON DELETE CASCADE,
	type          TEXT NOT NULL CHECK (type IN ('video', 'audio', 'subtitle')),
	number        INTEGER NOT NULL, -- per-type, 1-based; vodengine Track.Number
	codec         TEXT,
	language      TEXT,
	title         TEXT,
	is_default    BOOLEAN NOT NULL DEFAULT FALSE,
	is_forced     BOOLEAN NOT NULL DEFAULT FALSE,
	channels      INTEGER,
	width         INTEGER,
	height        INTEGER,
	UNIQUE (video_file_id, type, number)
);

CREATE TABLE images (
	id         TEXT PRIMARY KEY,
	owner_kind TEXT NOT NULL CHECK (owner_kind IN ('movie', 'series', 'season', 'episode')),
	owner_id   TEXT NOT NULL,
	kind       TEXT NOT NULL CHECK (kind IN ('poster', 'backdrop', 'thumb')),
	file_path  TEXT NOT NULL, -- relative to the data directory
	source_url TEXT,
	created_at BIGINT NOT NULL
);
CREATE INDEX images_owner ON images (owner_kind, owner_id, kind);
