-- The moss schema. Portable between SQLite and Postgres: ids as TEXT, times
-- as epoch milliseconds, JSON stored as TEXT, flags as BOOLEAN.
--
-- In pre-alpha this file is edited in place and old databases are recreated
-- (moss/AGENTS.md, "Migrations"). Parent tables come before the tables whose
-- foreign keys point at them.

-- ========================================================================
-- Accounts and access
-- ========================================================================

-- Runtime settings changed through the settings API. A row beats the matching
-- KOWNIP_* environment variable; removing the row falls back to the environment
-- or the default. Values are stored in their canonical text form, so the table
-- does not need a type per setting.
CREATE TABLE settings (
	key        TEXT PRIMARY KEY,
	value      TEXT NOT NULL,
	updated_at BIGINT NOT NULL
);

-- Values the server makes once and keeps, such as the id it reports to
-- Jellyfin apps (key server_id). They are not settings: nobody changes them.
CREATE TABLE server_values (
	key        TEXT PRIMARY KEY,
	value      TEXT NOT NULL,
	created_at BIGINT NOT NULL
);

-- Local accounts: users, their password credentials and their login sessions.
-- A session stores only the hash of the token handed to the client, so a
-- database read cannot mint a login.
CREATE TABLE users (
	id           TEXT PRIMARY KEY,
	username     TEXT NOT NULL UNIQUE,
	display_name TEXT NOT NULL,
	is_admin     BOOLEAN NOT NULL DEFAULT FALSE,
	disabled     BOOLEAN NOT NULL DEFAULT FALSE,
	created_at   BIGINT NOT NULL,
	updated_at   BIGINT NOT NULL,
	-- For the OIDC email claim.
	email TEXT,
	email_verified BOOLEAN NOT NULL DEFAULT FALSE,
	-- Set when a sign-in provider made the account locked, to wait for an
	-- admin (unknown_users 'pending'); cleared when the admin turns it on. It
	-- tells a waiting person from a disabled one.
	approval_requested_at BIGINT
);
CREATE UNIQUE INDEX users_email ON users (email);

CREATE TABLE credentials (
	user_id       TEXT PRIMARY KEY,
	password_hash TEXT NOT NULL,
	updated_at    BIGINT NOT NULL
);

CREATE TABLE auth_sessions (
	id           TEXT PRIMARY KEY,
	user_id      TEXT NOT NULL,
	token_hash   TEXT NOT NULL UNIQUE,
	created_at   BIGINT NOT NULL,
	last_seen_at BIGINT NOT NULL,
	expires_at   BIGINT NOT NULL,
	revoked_at   BIGINT,
	-- When a session's user last proved who they are: the sign-in that issued
	-- the session, or a later password or passkey check on it. Adding a passkey
	-- needs one in the last ten minutes.
	signed_in_at BIGINT NOT NULL DEFAULT 0,
	-- The outside account link the session signed in through, so an admin
	-- unlink ends the sessions it made. NULL for every other way in.
	signin_link_id TEXT,
	-- The id an app gave for the device it runs on (a Jellyfin app's DeviceId).
	-- A user has one open session per device: a new sign-in from the device
	-- ends the old one. NULL for a sign-in that names no device.
	device_id TEXT
);
CREATE INDEX auth_sessions_user_id ON auth_sessions (user_id);
CREATE INDEX auth_sessions_signin_link ON auth_sessions (signin_link_id);
CREATE INDEX auth_sessions_device ON auth_sessions (user_id, device_id);

-- Outside OpenID Connect providers people sign in to kownip with (Pocket ID,
-- Authelia, Authentik, a second moss). `secret` is the client secret, sealed
-- like an indexer key (platform::sealed); '' for a public client. The API
-- never returns it. `issuer` is the exact text discovery returns, so two
-- providers never share one and a link's issuer finds one provider.
-- `unknown_users` is what an outside account no kownip account uses gets:
-- refused, a locked account that waits for an admin, or an account at once.
-- No foreign keys: the deleting code removes dependent rows.
CREATE TABLE signin_providers (
	id            TEXT PRIMARY KEY,
	label         TEXT NOT NULL,
	label_key     TEXT NOT NULL UNIQUE,
	enabled       BOOLEAN NOT NULL,
	issuer        TEXT NOT NULL UNIQUE,
	client_id     TEXT NOT NULL,
	secret        TEXT NOT NULL,
	scopes        TEXT NOT NULL,
	unknown_users TEXT NOT NULL CHECK (unknown_users IN ('refuse', 'pending', 'create')),
	allow_http    BOOLEAN NOT NULL,
	ca_cert       TEXT,
	position      BIGINT NOT NULL,
	created_at    BIGINT NOT NULL,
	updated_at    BIGINT NOT NULL
);

-- Outside accounts that sign in as a user. (issuer, subject) is the outside
-- account (OIDC Core 5.7); the issuer is copied so a provider row cannot move
-- links to another issuer. A user may link any number of outside accounts,
-- one outside account serves one user. `email` and `username` are what the
-- provider last sent, for display only: no account is found by them.
CREATE TABLE signin_links (
	id           TEXT PRIMARY KEY,
	user_id      TEXT NOT NULL,
	provider_id  TEXT NOT NULL,
	issuer       TEXT NOT NULL,
	subject      TEXT NOT NULL,
	email        TEXT,
	username     TEXT,
	created_at   BIGINT NOT NULL,
	last_used_at BIGINT,
	UNIQUE (issuer, subject)
);
CREATE INDEX signin_links_provider ON signin_links (provider_id);
CREATE INDEX signin_links_user ON signin_links (user_id);

-- A permission is a row per user; admins hold every permission without a
-- row. No foreign keys: reads join on users, so rows of a deleted user are
-- ignored.
CREATE TABLE user_permissions (
	user_id    TEXT NOT NULL,
	permission TEXT NOT NULL,
	PRIMARY KEY (user_id, permission)
);

-- Library access grants per user. No foreign keys: rows are cleaned up by the
-- code that deletes their owner, as with watch_progress.
CREATE TABLE access_grants (
	principal_type TEXT NOT NULL CHECK (principal_type IN ('user')),
	principal_id   TEXT NOT NULL,
	scope_type     TEXT NOT NULL CHECK (scope_type IN ('library')),
	scope_id       TEXT NOT NULL,
	created_at     BIGINT NOT NULL,
	PRIMARY KEY (principal_type, principal_id, scope_type, scope_id)
);
CREATE INDEX access_grants_scope ON access_grants (scope_type, scope_id);

-- Per-user preferences that follow the person across devices, such as the
-- subtitle style. One row per user and key; the value is a JSON document that
-- moss stores and returns without reading inside it. The set of keys moss
-- accepts, and the size limit, live in src/accounts/preferences.
CREATE TABLE user_preferences (
	user_id    TEXT NOT NULL,
	key        TEXT NOT NULL,
	value      TEXT NOT NULL,
	updated_at BIGINT NOT NULL,
	PRIMARY KEY (user_id, key)
);

-- Shortcuts (KOW request 24, step 4): a user's saved title filters, shown as
-- rows. Stored by moss, not in user_preferences, so every client sees the same
-- list. filter is the JSON object of the title filter parameters; the HTTP
-- layer validates it before it is written. Deleting a user deletes theirs.
CREATE TABLE shortcuts (
	id         TEXT PRIMARY KEY,
	user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	name       TEXT NOT NULL,
	filter     TEXT NOT NULL,
	pinned     BOOLEAN NOT NULL DEFAULT FALSE,
	position   INTEGER NOT NULL DEFAULT 0,
	created_at BIGINT NOT NULL,
	updated_at BIGINT NOT NULL
);
CREATE INDEX shortcuts_user_position ON shortcuts (user_id, position, id);

-- ========================================================================
-- Metadata and images
-- ========================================================================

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
	-- The provider's guide of a series (every season and episode it lists, owned
	-- or not) lives in titles_metadata, as season and episode rows under the
	-- series row, in the provider namespace "<provider>:guide".
	absolute_number INTEGER,
	-- A title someone wants (a request) that no library holds yet. Such a row is
	-- kept by the sweep, and gets its guide and thumbnails like a library title.
	wanted BOOLEAN NOT NULL DEFAULT FALSE,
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

-- Ids of an item in external metadata sources (tmdb, imdb, tvdb, ...), so
-- adding a provider needs no schema change. owner_id has no foreign key.
CREATE TABLE external_ids (
	owner_kind  TEXT NOT NULL CHECK (owner_kind IN ('movie', 'series', 'season', 'episode')),
	owner_id    TEXT NOT NULL,
	provider    TEXT NOT NULL,
	external_id TEXT NOT NULL,
	PRIMARY KEY (owner_kind, owner_id, provider)
);
CREATE INDEX external_ids_lookup ON external_ids (provider, external_id);

-- Cast and crew. profile_url is the provider's absolute source URL of the
-- person's photo.
CREATE TABLE people (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    name TEXT NOT NULL,
    original_name TEXT NOT NULL,
    gender INTEGER NOT NULL,
    known_for_department TEXT NOT NULL,
    popularity DOUBLE PRECISION NOT NULL,
    profile_url TEXT NOT NULL,
    UNIQUE (provider, provider_id)
);

-- A credit has no id of its own: an owner's credits are replaced as a set and
-- read by owner, and this is the largest table (about 1,300 rows per series
-- with its seasons and episodes), so a key nothing reads is not worth its
-- column and index.
CREATE TABLE credits (
    owner_kind TEXT NOT NULL CHECK (owner_kind IN ('movie', 'series', 'season', 'episode')),
    owner_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    person_id TEXT NOT NULL REFERENCES people(id),
    provider_credit_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('cast', 'crew')),
    character_name TEXT NOT NULL,
    department TEXT NOT NULL,
    job TEXT NOT NULL,
    billing_order INTEGER,
    episode_count INTEGER NOT NULL
);
CREATE INDEX credits_owner ON credits (owner_kind, owner_id, kind, billing_order);
CREATE INDEX credits_person ON credits (person_id);

-- Downloaded images, under the data directory (file_path is relative to it).
-- An image belongs to a library item, to a titles_metadata row (owner
-- 'metadata', such as a guide episode's still) or to a person (owner 'person',
-- the people.id, one 'profile' photo). An episode keeps two stills: 'thumb'
-- (small, for lists) and 'still' (full size, for the episode details).
CREATE TABLE images (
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
CREATE INDEX images_owner ON images (owner_kind, owner_id, kind);

-- When a provider's changes feed was last read, so the timed refresh asks only
-- what changed since then. One row per (provider, scope).
CREATE TABLE provider_sync (
	provider    TEXT NOT NULL,
	scope       TEXT NOT NULL,
	last_run_at BIGINT NOT NULL,
	PRIMARY KEY (provider, scope)
);

-- ========================================================================
-- Libraries and catalog
-- ========================================================================

CREATE TABLE libraries (
	id              TEXT PRIMARY KEY,
	name            TEXT NOT NULL,
	kind            TEXT NOT NULL CHECK (kind IN ('movies', 'shows')),
	storage_type    TEXT NOT NULL DEFAULT 'local',
	root_path       TEXT NOT NULL,
	scan_interval_s INTEGER NOT NULL DEFAULT 0, -- 0 = manual scans only
	last_scan_at    BIGINT,
	created_at      BIGINT NOT NULL,
	-- Per-library updated_at (KOW request 24, caching). It moves on every change a
	-- title list can show: a scan, a metadata write, a file change, a library edit
	-- and an access change. Title and row responses take their ETag from the stamps
	-- of the libraries the user may see, so a revalidation answers 304 without a
	-- title query.
	updated_at BIGINT NOT NULL DEFAULT 0,
	-- auto_metadata is the per-library automatic-lookup switch: when off, a scan does
	-- not hand its new titles to metadata (docs/task-scheduler.md). It defaults
	-- to on.
	auto_metadata BOOLEAN NOT NULL DEFAULT TRUE,
	-- A library's scan schedule as text: an interval such as `6h0m0s`, a cron
	-- schedule such as `0 3 * * *`, or empty for the interval in scan_interval_s.
	-- scan_interval_s keeps the interval in seconds, and is 0 for cron or manual.
	scan_schedule TEXT NOT NULL DEFAULT '',
	-- lounge_sharing: whether members of a Lounge Room may watch this library's
	-- titles through a room pass. It defaults to on.
	lounge_sharing BOOLEAN NOT NULL DEFAULT TRUE
);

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
	updated_at          BIGINT NOT NULL,
	metadata_id TEXT REFERENCES titles_metadata (id) ON DELETE SET NULL,
	collection_id TEXT REFERENCES collections (id) ON DELETE SET NULL,
	-- rating is the numeric score the title sorts by (the provider's value, see
	-- ratingScore in catalog). ratings stays the full JSON list.
	rating DOUBLE PRECISION,
	-- Title management (docs/title-management.md, section 1). Every title starts
	-- unmonitored.
	--
	-- Monitoring. A flag on films, series, seasons and episodes. An episode is
	-- searched only when it, its season and its series are all monitored.
	-- profile_id NULL means the library default, else the first profile by name (as
	-- for requests). searched_at is when the wanted search last looked for the item.
	monitored BOOLEAN NOT NULL DEFAULT FALSE,
	profile_id TEXT,
	minimum_availability TEXT NOT NULL DEFAULT 'released' CHECK (minimum_availability IN ('announced', 'in_cinemas', 'released')),
	searched_at BIGINT,
	-- The wanted engine (design: docs/title-management.md, section 3).
	--
	-- A film's release dates by kind, from the provider (TMDB release_dates): the
	-- earliest theatrical, digital and physical date over every country, ISO
	-- dates. NULL when the provider lists none. `minimum_availability` is checked
	-- against them; `release_date` stands in for an unknown theatrical date.
	in_cinemas_date TEXT,
	digital_release_date TEXT,
	physical_release_date TEXT
);
CREATE INDEX movies_metadata ON movies (metadata_id);
CREATE INDEX movies_collection ON movies (collection_id, release_date);
-- Index per sort (global and per library), and per sort for year, the filter
-- that can match a large share of the catalog. Each sort key is the expression
-- the list orders by, with the id as the tie breaker, so an index walk stops at
-- the page size. Empty release dates and missing ratings are COALESCEd so
-- keyset paging never meets NULL. Collections hold few titles, so a collection
-- filter sorts its members in memory; genre and tag are matched on the sort
-- index (see src/catalog).
CREATE INDEX movies_added ON movies (added_at, id);
CREATE INDEX movies_library_added ON movies (library_id, added_at, id);
CREATE INDEX movies_release ON movies ((COALESCE(release_date, '')) DESC, id DESC);
CREATE INDEX movies_library_release ON movies (library_id, (COALESCE(release_date, '')) DESC, id DESC);
CREATE INDEX movies_rating ON movies ((COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX movies_library_rating ON movies (library_id, (COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX movies_title ON movies (sort_title, id);
CREATE INDEX movies_library_title ON movies (library_id, sort_title, id);
CREATE INDEX movies_year_added ON movies (year, added_at, id);
CREATE INDEX movies_year_release ON movies (year, (COALESCE(release_date, '')) DESC, id DESC);
CREATE INDEX movies_year_rating ON movies (year, (COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX movies_year_title ON movies (year, sort_title, id);
CREATE INDEX movies_collection_added ON movies (collection_id, added_at, id);
CREATE UNIQUE INDEX movies_library_metadata ON movies (library_id, metadata_id);

-- Shows: series, seasons and episodes. These mirror the movie columns that
-- apply, so metadata refreshes and browse work the same way.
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
	updated_at           BIGINT NOT NULL,
	metadata_id TEXT REFERENCES titles_metadata (id) ON DELETE SET NULL,
	rating DOUBLE PRECISION,
	monitored BOOLEAN NOT NULL DEFAULT FALSE,
	profile_id TEXT,
	series_type TEXT NOT NULL DEFAULT 'standard' CHECK (series_type IN ('standard', 'daily', 'anime')),
	monitor_new_seasons TEXT NOT NULL DEFAULT 'all' CHECK (monitor_new_seasons IN ('all', 'none')),
	-- How a series numbers its episodes. `seasons`: the aired seasons (the TVDB
	-- aired order when TVDB knows the series, else a TMDB episode group that
	-- splits a season TMDB folds into one, else the TMDB season list).
	-- `absolute`: one season 1 with every numbered episode in order. A change
	-- moves the episode rows in place (watch state, files and flags stay with
	-- the row).
	episode_order TEXT NOT NULL DEFAULT 'seasons' CHECK (episode_order IN ('seasons', 'absolute'))
);
CREATE INDEX series_metadata ON series (metadata_id);
CREATE INDEX series_added ON series (added_at, id);
CREATE INDEX series_library_added ON series (library_id, added_at, id);
CREATE INDEX series_release ON series ((COALESCE(first_air_date, '')) DESC, id DESC);
CREATE INDEX series_library_release ON series (library_id, (COALESCE(first_air_date, '')) DESC, id DESC);
CREATE INDEX series_rating ON series ((COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX series_library_rating ON series (library_id, (COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX series_title ON series (sort_title, id);
CREATE INDEX series_library_title ON series (library_id, sort_title, id);
CREATE INDEX series_year_added ON series (year, added_at, id);
CREATE INDEX series_year_release ON series (year, (COALESCE(first_air_date, '')) DESC, id DESC);
CREATE INDEX series_year_rating ON series (year, (COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX series_year_title ON series (year, sort_title, id);
CREATE UNIQUE INDEX series_library_metadata ON series (library_id, metadata_id);

CREATE TABLE seasons (
	id         TEXT PRIMARY KEY,
	series_id  TEXT NOT NULL REFERENCES series (id) ON DELETE CASCADE,
	number     INTEGER NOT NULL,
	title      TEXT,
	overview   TEXT,
	air_date   TEXT, -- ISO date
	added_at   BIGINT NOT NULL,
	updated_at BIGINT NOT NULL,
	metadata_id TEXT REFERENCES titles_metadata (id) ON DELETE SET NULL,
	monitored BOOLEAN NOT NULL DEFAULT FALSE,
	UNIQUE (series_id, number)
);
CREATE INDEX seasons_metadata ON seasons (metadata_id);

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
	metadata_id TEXT REFERENCES titles_metadata (id) ON DELETE SET NULL,
	has_file BOOLEAN NOT NULL DEFAULT FALSE,
	monitored BOOLEAN NOT NULL DEFAULT FALSE,
	searched_at BIGINT,
	-- The episode's place in the other order: in `seasons` order its place in
	-- the absolute list (season 1), in `absolute` order its aired season and
	-- number. Release matching and import accept either. NULL for specials and
	-- for rows no guide places.
	alt_season INTEGER,
	alt_number INTEGER,
	UNIQUE (season_id, number)
);
CREATE INDEX episodes_series ON episodes (series_id, number);
CREATE INDEX episodes_absolute ON episodes (series_id, absolute_number);
CREATE INDEX episodes_metadata ON episodes (metadata_id);
CREATE INDEX episodes_season_has_file ON episodes (season_id, has_file);

-- Tags for titles. Read support only: nothing writes this table yet, so it
-- stays empty until a write path exists. added_at copies the title's added_at
-- so a tag filter can walk (tag, added_at) in order. A row whose title is gone
-- is ignored by the reads, which join through the title tables.
CREATE TABLE title_tags (
	title_kind TEXT NOT NULL CHECK (title_kind IN ('movie', 'series')),
	title_id   TEXT NOT NULL,
	tag        TEXT NOT NULL,
	added_at   BIGINT NOT NULL,
	PRIMARY KEY (title_kind, title_id, tag)
);
CREATE INDEX title_tags_tag_added ON title_tags (tag, added_at, title_id);

-- What happened to a title: grabbed, imported, download_failed, file_deleted,
-- file_renamed, file_moved, upgraded, import_ignored. grab_id links the rows of
-- one download; data is JSON (indexer, client, size, reason, old and new path).
-- Deleting a title deletes its rows.
CREATE TABLE title_history (
	id           TEXT PRIMARY KEY,
	title_kind   TEXT NOT NULL CHECK (title_kind IN ('movie', 'series')),
	title_id     TEXT NOT NULL,
	episode_id   TEXT,
	event        TEXT NOT NULL,
	source_title TEXT,
	quality      TEXT,
	grab_id      TEXT,
	data         TEXT,
	created_at   BIGINT NOT NULL
);
CREATE INDEX title_history_title ON title_history (title_kind, title_id, created_at);
CREATE INDEX title_history_grab ON title_history (grab_id);

-- Folders the scan walk skips: a title deleted with its files kept.
CREATE TABLE scan_exclusions (
	library_id TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
	rel_path   TEXT NOT NULL,
	title      TEXT NOT NULL,
	created_at BIGINT NOT NULL,
	PRIMARY KEY (library_id, rel_path)
);

-- Files an import wrote and the scan has not added yet: the release name they
-- came from, so the scan can take the file's quality from it (quality_source
-- `release`) and write the `imported` history row. The scan deletes a mark when
-- it adds the file; a mark older than a week is dropped.
CREATE TABLE import_marks (
	library_id    TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
	rel_path      TEXT NOT NULL,
	release_title TEXT NOT NULL,
	grab_id       TEXT,
	created_at    BIGINT NOT NULL,
	-- The target of the import that left an import mark: the grab's `Target` as
	-- JSON, the title the importer wrote the file for. The scan puts the file on
	-- that title, whatever its folder is called.
	target TEXT,
	-- For an on-demand file (nothing on disk): its stream as JSON
	-- (moss_vodengine::storage::stream::OnDemand) and the file id it was
	-- imported under (a Usenet blob is named by it). The scan adds the file
	-- from the mark, with that id, and writes its stream_sources row.
	stream  TEXT,
	file_id TEXT,
	PRIMARY KEY (library_id, rel_path)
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
	probed_at   BIGINT,
	added_at    BIGINT NOT NULL,
	removed_at  BIGINT, -- soft delete, so a returning file is recognised
	-- The scan stamp (docs/task-scheduler.md, Q21): the id of the last scan that
	-- saw the file. When a walk finishes, live files of the library whose stamp is
	-- not the walk's id were not seen and are flagged removed. A walk that is
	-- interrupted and resumed keeps its id, so files stamped before the
	-- interruption are not flagged.
	scan_id TEXT,
	-- The quality of a file: a quality key from src/release/, the languages as a
	-- JSON array, the release group, and where they came from (`release`: the
	-- grabbed release name; `name`: the file name; `manual`: set by an
	-- administrator, never overwritten).
	quality TEXT,
	languages TEXT,
	release_group TEXT,
	quality_source TEXT CHECK (quality_source IN ('release', 'name', 'manual')),
	-- The release name a video file was imported from (the grab's release
	-- title). The upgrade rules score the held file by it: a renamed file
	-- ("Title (2021) WEBDL-1080p.mkv") no longer
	-- carries the group and tags its custom formats match. NULL for a file no
	-- import wrote; its own name is scored then.
	release_title TEXT,
	UNIQUE (library_id, rel_path)
);
CREATE INDEX video_files_owner ON video_files (owner_kind, owner_id);

-- The probe of a file: the full vodengine.MediaInfo JSON, about 10 KB. It has
-- its own table so a write to video_files (every scan stamps scan_id on every
-- file) does not rewrite it, and a read of video_files does not pass over it.
-- No row means the file is not probed.
CREATE TABLE video_file_media (
	file_id    TEXT PRIMARY KEY REFERENCES video_files (id) ON DELETE CASCADE,
	media_info TEXT NOT NULL
);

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
	-- Stream details (KOW request 21): the HDR format of a video track and the
	-- profile of an audio track, as the probe reports them. NULL means the probe
	-- did not say.
	hdr_format TEXT,
	profile TEXT,
	UNIQUE (video_file_id, type, number)
);

-- ========================================================================
-- Playback and progress
-- ========================================================================

-- Per-user playback progress. owner_id points at movies.id or episodes.id;
-- there is no foreign key, matching video_files.
CREATE TABLE watch_progress (
	user_id       TEXT NOT NULL,
	owner_kind    TEXT NOT NULL CHECK (owner_kind IN ('movie', 'episode')),
	owner_id      TEXT NOT NULL,
	video_file_id TEXT,
	position_ms   BIGINT NOT NULL,
	duration_ms   BIGINT NOT NULL,
	watched       BOOLEAN NOT NULL DEFAULT FALSE,
	updated_at    BIGINT NOT NULL,
	-- The player that saved the position and its save counter, so a save that
	-- arrives late does not replace a newer one. NULL when the save had no order.
	player_id TEXT,
	player_seq BIGINT,
	PRIMARY KEY (user_id, owner_kind, owner_id)
);
CREATE INDEX watch_progress_continue ON watch_progress (user_id, updated_at);

-- Per-user monotonic progress revision, retained when the last progress row is deleted.
CREATE TABLE progress_revisions (
    user_id TEXT PRIMARY KEY,
    revision BIGINT NOT NULL
);

-- Playback history: one row per playback session, for the admin insights. The
-- start endpoint writes the row when the session opens; the history recorder
-- (crates/playback/src/history) moves last_seen_at and bytes, and closes the
-- row when the session goes quiet or its link expires: ended_at is then the
-- last request, end_position_ms and completed come from watch_progress, and
-- watch_ms is how far the position moved forward, capped at last_seen_at minus
-- started_at. A request after the close reopens the row (ended_at back to
-- NULL); the next close computes the values again. A row a crash left open is
-- closed at the next start. owner_id points at movies.id or episodes.id and
-- series_id at series.id, with no foreign keys, so the history outlives a
-- deleted title. mode is `remux` or `transcode`; transcode_reason is empty
-- for a remux. video_* describe the source picture, 0 or empty when unknown.
CREATE TABLE playback_history (
	session_id        TEXT PRIMARY KEY,
	user_id           TEXT NOT NULL,
	owner_kind        TEXT NOT NULL CHECK (owner_kind IN ('movie', 'episode')),
	owner_id          TEXT NOT NULL,
	series_id         TEXT,
	library_id        TEXT NOT NULL,
	file_id           TEXT NOT NULL,
	client_name       TEXT NOT NULL,
	mode              TEXT NOT NULL CHECK (mode IN ('remux', 'transcode')),
	transcode_reason  TEXT NOT NULL,
	video_codec       TEXT NOT NULL,
	video_width       INTEGER NOT NULL,
	video_height      INTEGER NOT NULL,
	duration_ms       BIGINT NOT NULL,
	started_at        BIGINT NOT NULL,
	last_seen_at      BIGINT NOT NULL,
	ended_at          BIGINT,
	start_position_ms BIGINT NOT NULL,
	end_position_ms   BIGINT NOT NULL,
	watch_ms          BIGINT NOT NULL,
	completed         BOOLEAN NOT NULL DEFAULT FALSE,
	bytes             BIGINT NOT NULL,
	-- Why the row closed; empty while it is open. stopped: the player said
	-- stop. idle: no request for the drop gap (5 minutes). expired: the signed
	-- link expired. replaced: the same user opened the same title on the same
	-- client again. crashed: closed by the next start after a crash.
	end_reason        TEXT NOT NULL DEFAULT '' CHECK (end_reason IN
		('', 'stopped', 'idle', 'expired', 'replaced', 'crashed')),
	-- (Values are written by the recorder; empty means unknown.)
	-- direct_play: the source's own container and codecs, only cut into
	-- segments. direct_stream: a new container or converted audio, video
	-- copied. transcode: the video is re-encoded.
	play_method       TEXT NOT NULL DEFAULT '',
	client_version    TEXT NOT NULL DEFAULT '',
	-- The client address (see the trusted proxies) and whether it is outside
	-- the server's local networks.
	client_ip         TEXT NOT NULL DEFAULT '',
	remote            BOOLEAN NOT NULL DEFAULT FALSE,
	-- The transcode, as the start decided it. encoder_kind is hardware or
	-- software for a video transcode, empty otherwise.
	encoder_kind      TEXT NOT NULL DEFAULT '',
	encoder           TEXT NOT NULL DEFAULT '',
	tone_mapped       BOOLEAN NOT NULL DEFAULT FALSE,
	-- none, burned, stream (a track the manifest lists) or file (a document
	-- beside the stream).
	subtitle_delivery TEXT NOT NULL DEFAULT 'none',
	burned_subtitle_format TEXT NOT NULL DEFAULT '',
	-- What the player receives.
	out_video_codec   TEXT NOT NULL DEFAULT '',
	out_width         INTEGER NOT NULL DEFAULT 0,
	out_height        INTEGER NOT NULL DEFAULT 0,
	audio_language    TEXT NOT NULL DEFAULT '',
	audio_action      TEXT NOT NULL DEFAULT '',
	audio_channels    INTEGER NOT NULL DEFAULT 0,
	-- The saved position row read when the session opened, as the recorder
	-- needs it to end an earlier session of the same title (NULL: none).
	start_saved_at          BIGINT,
	start_saved_position_ms BIGINT NOT NULL DEFAULT 0,
	start_saved_duration_ms BIGINT NOT NULL DEFAULT 0,
	start_saved_watched     BOOLEAN NOT NULL DEFAULT FALSE
);
-- The insights read a range of start times, for everyone or for one user.
CREATE INDEX playback_history_started ON playback_history (started_at);
CREATE INDEX playback_history_user_started ON playback_history (user_id, started_at);
-- "Never started" asks whether a movie or a show has any row.
CREATE INDEX playback_history_owner ON playback_history (owner_id);
CREATE INDEX playback_history_series ON playback_history (series_id);

-- A playback start that was refused with a reason (not supported, no file,
-- policy, source not available): the admin insights list them. Kept 90 days;
-- the history recorder prunes older rows. title_id points at movies.id or
-- episodes.id with no foreign key.
CREATE TABLE playback_refusals (
	id          TEXT PRIMARY KEY,
	user_id     TEXT NOT NULL,
	title_id    TEXT NOT NULL,
	reason      TEXT NOT NULL,
	client_name TEXT NOT NULL DEFAULT '',
	refused_at  BIGINT NOT NULL
);
CREATE INDEX playback_refusals_at ON playback_refusals (refused_at);

-- What a player reported about its session (POST
-- /api/v1/playback/sessions/{id}/report): one row per session, the newest
-- report replaces the one before.
CREATE TABLE playback_reports (
	session_id    TEXT PRIMARY KEY,
	user_id       TEXT NOT NULL,
	reported_at   BIGINT NOT NULL,
	first_frame   BOOLEAN NOT NULL,
	first_frame_ms BIGINT,
	error_code    TEXT NOT NULL DEFAULT '',
	error_message TEXT NOT NULL DEFAULT '',
	stall_count   INTEGER NOT NULL DEFAULT 0,
	stall_ms      BIGINT NOT NULL DEFAULT 0,
	played_ms     BIGINT NOT NULL DEFAULT 0
);

-- The daily record: per UTC day (`YYYY-MM-DD`), the most playback sessions and
-- transcodes open at once, the peak send speed and the media bytes sent, folded
-- from the 10-second metrics samples. peak_at is the first sample that saw
-- peak_streams. Rows are written about once a minute with MAX for the peaks
-- and + for bytes, so a restart adds to the day instead of replacing it.
CREATE TABLE playback_daily (
	day              TEXT PRIMARY KEY,
	peak_streams     BIGINT NOT NULL,
	peak_transcodes  BIGINT NOT NULL,
	peak_bytes_per_s BIGINT NOT NULL,
	bytes            BIGINT NOT NULL,
	peak_at          BIGINT NOT NULL
);

-- ========================================================================
-- Tasks and jobs
-- ========================================================================

-- Task scheduler (docs/task-scheduler.md): jobs, tasks and the stored job log.
-- A job groups tasks that share a purpose (a scan, a metadata pass); a task is
-- one unit of work. Succeeded tasks are deleted and only counted on the job.
-- Times are epoch milliseconds; JSON columns are TEXT.
CREATE TABLE jobs (
	id           TEXT PRIMARY KEY,
	kind         TEXT NOT NULL,
	key          TEXT NOT NULL,
	priority     INTEGER NOT NULL,
	state        TEXT NOT NULL,
	created_by   TEXT,
	params       TEXT,
	progress     TEXT,
	result       TEXT,
	warnings     TEXT,
	error        TEXT,
	tasks_total  INTEGER NOT NULL DEFAULT 0,
	tasks_done   INTEGER NOT NULL DEFAULT 0,
	tasks_failed INTEGER NOT NULL DEFAULT 0,
	created_at   BIGINT NOT NULL,
	started_at   BIGINT,
	finished_at  BIGINT,
	-- The request that created the job, for error reports: a report for a
	-- request finds its job without a time search. NULL for jobs moss started
	-- on its own.
	request_id TEXT,
	-- What a job runs on, in words ("Dune (2021)", "Severance · Season 2"),
	-- for the jobs whose key names a row and not something a client can name
	-- itself: request-search, title-search and title-move.
	subject TEXT
);
-- One active job per (kind, key).
CREATE UNIQUE INDEX jobs_active ON jobs (kind, key) WHERE state IN ('queued', 'running', 'paused');
CREATE INDEX jobs_created ON jobs (created_at);
CREATE INDEX jobs_request ON jobs (request_id);

CREATE TABLE tasks (
	id           TEXT PRIMARY KEY,
	job_id       TEXT REFERENCES jobs (id) ON DELETE CASCADE,
	kind         TEXT NOT NULL,
	key          TEXT NOT NULL,
	payload      TEXT NOT NULL,
	priority     INTEGER NOT NULL,
	boost        INTEGER NOT NULL DEFAULT 0,
	bumped       INTEGER NOT NULL DEFAULT 0,
	state        TEXT NOT NULL,
	attempts     INTEGER NOT NULL DEFAULT 0,
	idle_retries INTEGER NOT NULL DEFAULT 0,
	run_after    BIGINT NOT NULL,
	retry_at     BIGINT,
	checkpoint   TEXT,
	last_error   TEXT,
	created_at   BIGINT NOT NULL,
	started_at   BIGINT,
	finished_at  BIGINT
);
-- One live task per (kind, key); this is what deduplicates enqueues.
CREATE UNIQUE INDEX tasks_active ON tasks (kind, key) WHERE state IN ('pending', 'running');
CREATE INDEX tasks_job ON tasks (job_id, state);
CREATE INDEX tasks_state ON tasks (state, run_after);
CREATE INDEX tasks_retry ON tasks (retry_at) WHERE retry_at IS NOT NULL;

CREATE TABLE job_logs (
	job_id  TEXT NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
	seq     INTEGER NOT NULL,
	at      BIGINT NOT NULL,
	level   TEXT NOT NULL,
	message TEXT NOT NULL,
	attrs   TEXT,
	PRIMARY KEY (job_id, seq)
);
CREATE INDEX job_logs_at ON job_logs (at);

-- ========================================================================
-- Release choice and acquisition
-- ========================================================================

-- Size limits the administrator changed, per quality, in MB per minute of
-- runtime. A quality with no row here has its built-in limits. A NULL
-- preferred size or maximum means none.
CREATE TABLE quality_sizes (
    quality TEXT PRIMARY KEY,
    min_mb DOUBLE PRECISION NOT NULL,
    preferred_mb DOUBLE PRECISION,
    max_mb DOUBLE PRECISION
);

-- Quality profiles. `body` is the profile as JSON (items, cutoff, upgrade
-- switch, format scores). `name_key` is the lower-case name: it is unique.
CREATE TABLE quality_profiles (
    id TEXT PRIMARY KEY,
    name_key TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);

-- Custom formats: a name plus conditions on a release. `body` is the format
-- as JSON (name and conditions). `name_key` is the lower-case name: it is
-- unique. A profile's score for a format is in the profile's own body.
CREATE TABLE custom_formats (
    id TEXT PRIMARY KEY,
    name_key TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);

-- Titles the administrator gave to qualities, for file naming. A quality
-- with no row here uses its own name as its title.
CREATE TABLE quality_titles (
    quality TEXT PRIMARY KEY,
    title TEXT NOT NULL
);

-- The quality profile a request uses for a library when it names none.
CREATE TABLE library_profiles (
    library_id TEXT PRIMARY KEY REFERENCES libraries (id) ON DELETE CASCADE,
    profile_id TEXT NOT NULL REFERENCES quality_profiles (id) ON DELETE CASCADE
);

-- The file naming settings: one row, the whole config as JSON (formats, colon
-- replacement, multi-episode style). No row means the defaults. Movies and
-- shows share it.
CREATE TABLE naming_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    body TEXT NOT NULL,
    updated_at BIGINT NOT NULL
);

-- Indexers (Newznab and Torznab feeds). `body` is the indexer's settings as
-- JSON (kind, base URL, categories, priority, ...). `name_key` is the
-- lower-case name: it is unique. `secret` is the API key; the API never shows
-- it. `caps` is the JSON of the last successful caps answer, NULL before one.
CREATE TABLE indexers (
    id TEXT PRIMARY KEY,
    name_key TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    secret TEXT NOT NULL,
    caps TEXT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    -- Whether an indexer's base URL is on the local network, decided when the
    -- indexer is saved or tested (and once at start for rows not decided yet): an IP
    -- literal that is local, or a name that resolved only to local addresses.
    -- Only a local base may reach the local network (indexer outbound rule).
    -- NULL: not decided yet (the name did not resolve); treated as public.
    base_local BOOLEAN
);

-- How each indexer is doing. `failures` counts failed calls in a row. The
-- indexer is not asked until `paused_until` (milliseconds); `pause_reason`
-- is `failing` (back-off after failures) or `limit` (the indexer said its
-- request limit is used up). `grabs_paused_until` stops only file fetches,
-- after the indexer said its download limit is used up.
CREATE TABLE indexer_status (
    indexer_id TEXT PRIMARY KEY REFERENCES indexers (id) ON DELETE CASCADE,
    failures INTEGER NOT NULL DEFAULT 0,
    paused_until BIGINT,
    pause_reason TEXT,
    grabs_paused_until BIGINT,
    last_error TEXT,
    last_failure_at BIGINT
);

-- One row per request sent to an indexer (`kind` = 'query') or file fetched
-- from it ('grab'), counted against the indexer's limits. Rows older than a
-- day are deleted as new ones are written.
CREATE TABLE indexer_hits (
    id TEXT PRIMARY KEY,
    indexer_id TEXT NOT NULL REFERENCES indexers (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    at BIGINT NOT NULL
);
CREATE INDEX indexer_hits_window ON indexer_hits (indexer_id, kind, at);

-- Search results kept for reuse. `query_key` is a hash of the query and of
-- the indexer settings that shape the answer, so a settings change misses.
-- `body` is the JSON list of items. Rows past the longest cache time (a day)
-- are deleted as new ones are written.
CREATE TABLE indexer_cache (
    indexer_id TEXT NOT NULL REFERENCES indexers (id) ON DELETE CASCADE,
    query_key TEXT NOT NULL,
    body TEXT NOT NULL,
    fetched_at BIGINT NOT NULL,
    PRIMARY KEY (indexer_id, query_key)
);

-- The RSS feed check: per indexer, the newest publish time (milliseconds) it
-- has read, so the next check skips older items, and when it last read.
CREATE TABLE indexer_rss (
    indexer_id TEXT PRIMARY KEY REFERENCES indexers (id) ON DELETE CASCADE,
    last_published BIGINT,
    read_at BIGINT NOT NULL
);

-- Download clients (SABnzbd, qBittorrent, ...). Same layout as `indexers`:
-- `secret` is the API key or password.
CREATE TABLE download_clients (
    id TEXT PRIMARY KEY,
    name_key TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    secret TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);

-- Remote path mappings: on `host`, the client's `remote_path` is moss's
-- `local_path`. `match_key` is the lower-case host and the remote path
-- without a trailing separator: it is unique.
CREATE TABLE remote_path_mappings (
    id TEXT PRIMARY KEY,
    match_key TEXT NOT NULL UNIQUE,
    host TEXT NOT NULL,
    remote_path TEXT NOT NULL,
    local_path TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);

-- Releases sent to a download client. `client_id` is NULL once the client is
-- deleted; the row stays as history. `client_item_id` is the client's id for
-- the item (SABnzbd nzo_id, torrent info hash). `target` is JSON naming what
-- the release is for (a film or episodes), NULL for a grab with no title.
-- `state`: grabbed, downloading, completed, imported, failed, lost, removed.
CREATE TABLE grabs (
    id TEXT PRIMARY KEY,
    client_id TEXT REFERENCES download_clients (id) ON DELETE SET NULL,
    client_name TEXT NOT NULL,
    client_item_id TEXT NOT NULL,
    protocol TEXT NOT NULL,
    indexer_id TEXT,
    release_title TEXT NOT NULL,
    guid TEXT NOT NULL,
    info_hash TEXT,
    size BIGINT,
    quality TEXT,
    target TEXT,
    state TEXT NOT NULL,
    message TEXT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    -- How many polls in a row did not find the grab in its client. At 3 the
    -- grab is lost.
    missing_polls INTEGER NOT NULL DEFAULT 0,
    request_id TEXT,
    -- The custom formats (JSON array of {name, score}) and the audio languages
    -- (JSON array of language names) a release was grabbed with.
    custom_formats TEXT NOT NULL DEFAULT '[]',
    languages TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX grabs_state ON grabs (state);
CREATE INDEX grabs_created ON grabs (created_at);
CREATE INDEX grabs_request ON grabs (request_id);

-- Releases that failed and must not be grabbed again. A torrent is matched
-- by `info_hash` when it has one, anything else by `release_title` (ignoring
-- case). `grab_id` is the grab that failed, NULL for an entry an
-- administrator added.
CREATE TABLE blocklist (
    id TEXT PRIMARY KEY,
    release_title TEXT NOT NULL,
    info_hash TEXT,
    protocol TEXT NOT NULL,
    indexer_id TEXT,
    grab_id TEXT,
    reason TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX blocklist_created ON blocklist (created_at);

-- ========================================================================
-- Usenet
-- ========================================================================

-- The PAR2 set and posted date of a built-in Usenet download, kept at import
-- while the NZB is still there. Later checks and repair use them.
--
-- The key is the engine job id (`download_id`, the grab's client item id).
-- An on-demand file finds its row through stream_sources.job_id:
-- video_files -> stream_sources -> usenet_downloads. The grab id is kept
-- too. No foreign keys: the grab and file rows can go first.
CREATE TABLE usenet_downloads (
    download_id   TEXT PRIMARY KEY,
    grab_id       TEXT,
    release_title TEXT NOT NULL,
    posted_at     BIGINT,
    created_at    BIGINT NOT NULL,
    -- The import's article check (`full` or `sample`). A `full` import counts
    -- as the first health check.
    verify TEXT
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

-- Health checks of on-demand Usenet files (catalog files whose bytes are
-- fetched from the provider as they are read).
--
-- One row per on-demand Usenet catalog file (stream_sources kind `usenet`).
-- `job_id` is its engine job (finds the usenet_downloads row). `stream_key` is
-- its stream version (`usenet-<layout_key>-<size>`): a read that met a missing
-- article names the file by it. Times are Unix ms.
-- `state`: unknown, healthy, suspect, unhealthy or inconclusive. `misses`
-- counts checks in a row that found articles gone; `missing_count` is the
-- number of articles gone at the last check.
CREATE TABLE usenet_health (
    file_id       TEXT PRIMARY KEY REFERENCES video_files (id) ON DELETE CASCADE,
    job_id        TEXT,
    stream_key    TEXT,
    posted_at     BIGINT,
    last_check_at BIGINT,
    next_check_at BIGINT NOT NULL,
    state         TEXT NOT NULL,
    misses        INTEGER NOT NULL DEFAULT 0,
    missing_count INTEGER NOT NULL DEFAULT 0,
    last_error    TEXT,
    updated_at    BIGINT NOT NULL
);
CREATE INDEX usenet_health_next_check ON usenet_health (next_check_at);
CREATE INDEX usenet_health_stream_key ON usenet_health (stream_key);

-- ========================================================================
-- Requests and issues
-- ========================================================================

-- Requests: someone asked for a film, or episodes of a season. `metadata_id`
-- is the titles_metadata row (a film or a series). `episodes` is a JSON
-- array of episode numbers; NULL or empty with a season asks for the whole
-- season. `state`: pending (waits for an administrator), wanted (searching),
-- grabbed (a download is open; `grab_id`), available (imported), declined,
-- cancelled.
CREATE TABLE requests (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    metadata_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    library_id TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    season INTEGER,
    episodes TEXT,
    state TEXT NOT NULL,
    reason TEXT,
    grab_id TEXT,
    approved_by TEXT,
    searched_at BIGINT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    -- The options the request's creator picked, as JSON (tags, folder, client
    -- pin, monitor, search).
    options TEXT,
    -- A request's search runs as a scheduler job (`job_id` is the last one),
    -- a request holds many grabs (`grabs.request_id`), and a request whose
    -- download failed for a reason that may pass (the Usenet provider was
    -- unavailable) is searched again at `retry_at`, after `retry_count` such
    -- failures in a row.
    job_id TEXT,
    retry_at BIGINT,
    retry_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX requests_state ON requests (state);
CREATE INDEX requests_user ON requests (user_id);
CREATE INDEX requests_grab ON requests (grab_id);
-- One open request per title, library and season (a film: per title and
-- library; a series request with no season, which stands for every season
-- until it is split, counts as season -1). Open is pending, wanted or
-- grabbed.
CREATE UNIQUE INDEX requests_open_unique
    ON requests (metadata_id, library_id, (COALESCE(season, -1)))
    WHERE state IN ('pending', 'wanted', 'grabbed');

-- Errors users sent to the admin. `report` is a scrubbed snapshot of the
-- troubleshooting report, so it outlives the stored log. Deleting the user
-- keeps the issue: `reporter_id` becomes NULL and `reporter_name` stays.
-- `status` is `open` or `resolved`. Times are epoch milliseconds.
-- `item_id` is the film, series or episode the issue is about (no foreign
-- key: the issue outlives the title).
CREATE TABLE issues (
    id TEXT PRIMARY KEY,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    reporter_id TEXT REFERENCES users (id) ON DELETE SET NULL,
    reporter_name TEXT NOT NULL,
    request_id TEXT,
    job_id TEXT,
    code TEXT NOT NULL,
    status TEXT NOT NULL,
    title TEXT NOT NULL,
    note TEXT NOT NULL,
    report TEXT NOT NULL,
    resolved_at BIGINT,
    resolved_by TEXT,
    item_id TEXT
);
CREATE INDEX issues_status ON issues (status, id);
CREATE INDEX issues_reporter_request ON issues (reporter_id, request_id);

-- ========================================================================
-- Lounges
-- ========================================================================

-- Lounge rooms: a saved room, so it survives a restart. A room is one row; its
-- members, invites and room passes hang off it and go with it. A user is in at
-- most one room. settings is JSON text. A room with no title is Idle and holds
-- neither item_id nor file_id.
CREATE TABLE lounges (
	id             TEXT PRIMARY KEY,
	code           TEXT NOT NULL UNIQUE,
	host_user_id   TEXT NOT NULL,
	item_id        TEXT,
	file_id        TEXT,
	duration_ms    BIGINT NOT NULL,
	settings       TEXT NOT NULL,
	phase          TEXT NOT NULL,
	position_ms    BIGINT NOT NULL,
	anchor_ms      BIGINT NOT NULL,
	rev            BIGINT NOT NULL,
	created_at     BIGINT NOT NULL,
	last_active_at BIGINT NOT NULL
);
CREATE INDEX lounges_last_active ON lounges (last_active_at);

CREATE TABLE lounge_members (
	lounge_id TEXT NOT NULL REFERENCES lounges (id) ON DELETE CASCADE,
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	name      TEXT NOT NULL,
	joined_at BIGINT NOT NULL,
	PRIMARY KEY (lounge_id, user_id),
	UNIQUE (user_id)
);

CREATE TABLE lounge_invites (
	lounge_id TEXT NOT NULL REFERENCES lounges (id) ON DELETE CASCADE,
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	PRIMARY KEY (lounge_id, user_id)
);

CREATE TABLE lounge_passes (
	lounge_id TEXT NOT NULL REFERENCES lounges (id) ON DELETE CASCADE,
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	PRIMARY KEY (lounge_id, user_id)
);

-- ========================================================================
-- OIDC and passkeys
-- ========================================================================

-- Passkeys (WebAuthn credentials) for signing in without a password.
-- passkey_users holds each user's WebAuthn user handle: a random UUID, not the
-- moss user id, so the id never leaves the server inside an authenticator.
-- passkeys.passkey is the webauthn-rs Passkey as JSON (public key, counter,
-- backup flags); it holds no secret.
CREATE TABLE passkey_users (
	user_id    TEXT PRIMARY KEY,
	handle     TEXT NOT NULL UNIQUE,
	created_at BIGINT NOT NULL
);

CREATE TABLE passkeys (
	id            TEXT PRIMARY KEY,
	user_id       TEXT NOT NULL,
	name          TEXT NOT NULL,
	credential_id TEXT NOT NULL UNIQUE,
	passkey       TEXT NOT NULL,
	created_at    BIGINT NOT NULL,
	last_used_at  BIGINT
);
CREATE INDEX passkeys_user_id ON passkeys (user_id);

-- One-time login codes an administrator creates for a user. Only the SHA-256
-- of a code is stored, so a database read cannot sign anyone in. A code is
-- used once (used_at) and expires (expires_at).
CREATE TABLE login_codes (
	id         TEXT PRIMARY KEY,
	user_id    TEXT NOT NULL,
	code_hash  TEXT NOT NULL UNIQUE,
	created_by TEXT NOT NULL,
	created_at BIGINT NOT NULL,
	expires_at BIGINT NOT NULL,
	used_at    BIGINT
);
CREATE INDEX login_codes_user_id ON login_codes (user_id);

-- Devices with no keyboard (a TV app) that wait to sign in. The device keeps
-- the secret (only its SHA-256 is stored) and shows the code; a signed-in user
-- approves the code, which sets user_id. session_seal is the session token the
-- redeem issued, sealed with a key made from the secret, so a retry gives the
-- same session. A row goes when it expires.
CREATE TABLE device_signins (
	id           TEXT PRIMARY KEY,
	secret_hash  TEXT NOT NULL UNIQUE,
	code         TEXT NOT NULL UNIQUE,
	app_name     TEXT NOT NULL,
	app_version  TEXT NOT NULL,
	device_id    TEXT NOT NULL,
	device_name  TEXT NOT NULL,
	created_at   BIGINT NOT NULL,
	expires_at   BIGINT NOT NULL,
	user_id      TEXT REFERENCES users (id) ON DELETE CASCADE,
	approved_at  BIGINT,
	session_seal TEXT
);

-- OIDC token signing keys. Only the public half is stored here (as a JWK);
-- the private key is a file under <data dir>/oidc/, so a database read cannot
-- sign a token. retired_at is set when a newer key takes over; a retired key
-- stays published until every token it signed has expired.
CREATE TABLE oidc_signing_keys (
	kid        TEXT PRIMARY KEY,
	alg        TEXT NOT NULL,
	public_jwk TEXT NOT NULL,
	created_at BIGINT NOT NULL,
	retired_at BIGINT
);

-- Apps that sign in through moss (OIDC clients) and their secrets (hashed).
CREATE TABLE oidc_clients (
	id                        TEXT PRIMARY KEY,
	name                      TEXT NOT NULL,
	redirect_uris             TEXT NOT NULL,
	post_logout_redirect_uris TEXT NOT NULL,
	is_public                 BOOLEAN NOT NULL,
	require_pkce              BOOLEAN NOT NULL,
	skip_consent              BOOLEAN NOT NULL,
	allow_http_redirects      BOOLEAN NOT NULL,
	access_token_ttl_s        BIGINT NOT NULL,
	refresh_token_ttl_s       BIGINT NOT NULL,
	created_at                BIGINT NOT NULL,
	updated_at                BIGINT NOT NULL
);

CREATE TABLE oidc_client_secrets (
	id           TEXT PRIMARY KEY,
	client_id    TEXT NOT NULL,
	secret_hash  TEXT NOT NULL UNIQUE,
	prefix       TEXT NOT NULL,
	created_at   BIGINT NOT NULL,
	last_used_at BIGINT
);
CREATE INDEX oidc_client_secrets_client_id ON oidc_client_secrets (client_id);

-- The OIDC sign-in flow: pending authorize requests waiting for the web app
-- (interactions), what each user agreed to share with each app (consents),
-- and one-time authorization codes (only their hash is stored).
CREATE TABLE oidc_interactions (
	id             TEXT PRIMARY KEY,
	client_id      TEXT NOT NULL,
	redirect_uri   TEXT NOT NULL,
	scope          TEXT NOT NULL,
	state          TEXT,
	nonce          TEXT,
	code_challenge TEXT,
	response_mode  TEXT NOT NULL,
	force_login    BOOLEAN NOT NULL,
	force_consent  BOOLEAN NOT NULL,
	created_at     BIGINT NOT NULL,
	expires_at     BIGINT NOT NULL
);

CREATE TABLE oidc_consents (
	user_id      TEXT NOT NULL,
	client_id    TEXT NOT NULL,
	scope        TEXT NOT NULL,
	granted_at   BIGINT NOT NULL,
	last_used_at BIGINT NOT NULL,
	PRIMARY KEY (user_id, client_id)
);

CREATE TABLE oidc_auth_codes (
	code_hash      TEXT PRIMARY KEY,
	client_id      TEXT NOT NULL,
	user_id        TEXT NOT NULL,
	redirect_uri   TEXT NOT NULL,
	scope          TEXT NOT NULL,
	nonce          TEXT,
	code_challenge TEXT,
	auth_time      BIGINT NOT NULL,
	created_at     BIGINT NOT NULL,
	expires_at     BIGINT NOT NULL,
	used_at        BIGINT,
	family_id TEXT
);

-- OIDC refresh tokens (only their hash is stored) and the family each one
-- belongs to. A family is every refresh token descended from one
-- authorization code; revoking the family revokes them all and also the
-- access tokens issued from them. A rotated token stays usable for a short
-- grace window so a retried refresh does not sign the app out.
CREATE TABLE oidc_refresh_tokens (
	id          TEXT PRIMARY KEY,
	token_hash  TEXT NOT NULL UNIQUE,
	family_id   TEXT NOT NULL,
	client_id   TEXT NOT NULL,
	user_id     TEXT NOT NULL,
	scope       TEXT NOT NULL,
	auth_time   BIGINT NOT NULL,
	created_at  BIGINT NOT NULL,
	expires_at  BIGINT NOT NULL,
	rotated_at  BIGINT,
	revoked_at  BIGINT
);
CREATE INDEX oidc_refresh_tokens_family ON oidc_refresh_tokens (family_id);
CREATE INDEX oidc_refresh_tokens_user ON oidc_refresh_tokens (user_id, client_id);

-- ========================================================================
-- Segments
-- ========================================================================

-- Media segments (intro, recap, credits, post-credits scene, preview) per video
-- file. segment_sources keeps every candidate from every source; the resolver
-- writes the chosen set to media_segments. Both are keyed by content_key (size
-- and probed duration), not the file version: a row with another key is stale.
CREATE TABLE segment_sources (
	id          TEXT PRIMARY KEY,
	file_id     TEXT NOT NULL REFERENCES video_files (id) ON DELETE CASCADE,
	content_key TEXT NOT NULL,
	source      TEXT NOT NULL,
	kind        TEXT NOT NULL,
	start_ms    BIGINT NOT NULL,
	end_ms      BIGINT, -- NULL = to the end of the file
	is_final    BOOLEAN NOT NULL DEFAULT FALSE,
	confidence  DOUBLE PRECISION NOT NULL,
	ref_duration_ms BIGINT, -- duration of the release the source timed, when known
	detail      TEXT, -- source-specific JSON
	created_at  BIGINT NOT NULL
);
CREATE INDEX segment_sources_file ON segment_sources (file_id, source);

CREATE TABLE media_segments (
	id          TEXT PRIMARY KEY,
	file_id     TEXT NOT NULL REFERENCES video_files (id) ON DELETE CASCADE,
	content_key TEXT NOT NULL,
	kind        TEXT NOT NULL,
	start_ms    BIGINT NOT NULL,
	end_ms      BIGINT,
	is_final    BOOLEAN NOT NULL DEFAULT FALSE,
	source      TEXT NOT NULL,
	confidence  DOUBLE PRECISION NOT NULL,
	locked      BOOLEAN NOT NULL DEFAULT FALSE,
	updated_at  BIGINT NOT NULL
);
CREATE INDEX media_segments_file ON media_segments (file_id);

-- One row per season that intro and credits detection compared: the files and
-- content keys it compared (a digest), so the planner compares a season again
-- only when its files change.
CREATE TABLE segment_runs (
	season_id TEXT PRIMARY KEY REFERENCES seasons (id) ON DELETE CASCADE,
	input     TEXT NOT NULL,
	ran_at    BIGINT NOT NULL
);

-- The same for a movie file: credits detection on its own features. The input
-- is the features key (content key and credits model).
CREATE TABLE segment_file_runs (
	file_id TEXT PRIMARY KEY REFERENCES video_files (id) ON DELETE CASCADE,
	input   TEXT NOT NULL,
	ran_at  BIGINT NOT NULL
);

-- Community lookups (TheIntroDB, AniSkip): the last answer per file and
-- source, so a file is asked again only when it changed or its answer aged
-- (7 days with no data, 30 days with data).
CREATE TABLE segment_lookups (
	file_id     TEXT NOT NULL REFERENCES video_files (id) ON DELETE CASCADE,
	source      TEXT NOT NULL,
	content_key TEXT NOT NULL,
	fetched_at  BIGINT NOT NULL,
	found       BIGINT NOT NULL,
	PRIMARY KEY (file_id, source)
);

-- Bulk syncs (the IntroDB export): when, and the sha256 imported.
CREATE TABLE segment_syncs (
	source    TEXT PRIMARY KEY,
	synced_at BIGINT NOT NULL,
	marker    TEXT NOT NULL
);

-- Which files intro and credits detection reads, and which segment kinds an
-- admin locked.
--
-- segment_scope: one row per library (mode off, new or all; no row = all) and
-- per series (mode include or exclude, overriding its library). For a library
-- in mode new, only files added at or after `since` are read.
--
-- A library row may also set a daily read budget (budget_bytes, NULL = none):
-- once the bytes read that day (segment_reads) reach it, scheduled reads of
-- older files wait for the next day. Every read counts; new files and "detect
-- now" are never held back.
--
-- segment_locks: a kind of a file whose segments an admin set (or confirmed).
-- No source changes a locked kind; a lock with no media_segments rows hides
-- that kind. Like media_segments, keyed by content_key: a lock with another
-- key is stale.
CREATE TABLE segment_scope (
	owner_kind TEXT NOT NULL, -- 'library' or 'series'
	owner_id   TEXT NOT NULL,
	mode       TEXT NOT NULL,
	since      BIGINT,
	budget_bytes BIGINT,
	updated_at BIGINT NOT NULL,
	PRIMARY KEY (owner_kind, owner_id)
);

-- Bytes detection read per library per server-local day (YYYY-MM-DD).
CREATE TABLE segment_reads (
	library_id TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
	day        TEXT NOT NULL,
	bytes      BIGINT NOT NULL,
	PRIMARY KEY (library_id, day)
);

CREATE TABLE segment_locks (
	file_id     TEXT NOT NULL REFERENCES video_files (id) ON DELETE CASCADE,
	content_key TEXT NOT NULL,
	kind        TEXT NOT NULL,
	updated_by  TEXT NOT NULL DEFAULT '',
	updated_at  BIGINT NOT NULL,
	PRIMARY KEY (file_id, kind)
);

-- ========================================================================
-- Export
-- ========================================================================

-- Access keys: long-lived, revocable credentials other apps (a .strm export,
-- WebDAV) read file bytes with. A key acts as its user for library
-- visibility. The secret is `ksk_` + base64url of 32 random bytes and is
-- never stored: `secret_sha256` is the lowercase hex SHA-256 of it (full
-- entropy, so no slow hash). HTTP Basic finds a key by it, and per-file URL
-- macs are keyed by it. A revoked key is kept (`revoked_at` set) and
-- refused. Times are Unix ms.
CREATE TABLE access_keys (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    user_id       TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    secret_sha256 TEXT NOT NULL,
    created_at    BIGINT NOT NULL,
    last_used_at  BIGINT,
    revoked_at    BIGINT
);
CREATE UNIQUE INDEX access_keys_secret ON access_keys (secret_sha256);
CREATE INDEX access_keys_user ON access_keys (user_id);

-- The on-demand files: a catalog file with a row here has no bytes on disk; a
-- built-in engine fetches them as they are read. Its `video_files.rel_path` has
-- the real video extension and nothing is at that path.
--
-- `kind` is `usenet` or `torrent`. `source_key` is what the bytes depend on:
-- for `usenet` empty (provider-free), for `torrent` the info hash. A download
-- client's dependents (the files that would lose their source if the client
-- went) are counted from this table. `name` is the file's path in its release,
-- `size` the stream's size in bytes.
--
-- usenet: the post list is a blob in the Usenet engine's folder
-- (`usenet/layouts/<2>/<2>/<file_id>.layout`, crates/download/src/engine_usenet/layouts.rs);
-- `layout_key` is its hash and `job_id` the engine job (`usenet_downloads`).
-- torrent: `torrent_hash` and `torrent_file` (the file's index in the torrent).
-- `updated_at` is Unix ms.
CREATE TABLE stream_sources (
    file_id      TEXT PRIMARY KEY REFERENCES video_files (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('usenet', 'torrent')),
    source_key   TEXT NOT NULL,
    name         TEXT NOT NULL,
    size         BIGINT NOT NULL,
    job_id       TEXT,
    layout_key   TEXT,
    torrent_hash TEXT,
    torrent_file INTEGER,
    updated_at   BIGINT NOT NULL,
    CHECK ((kind = 'usenet' AND layout_key IS NOT NULL AND torrent_hash IS NULL
            AND torrent_file IS NULL)
        OR (kind = 'torrent' AND torrent_hash IS NOT NULL AND torrent_file IS NOT NULL
            AND layout_key IS NULL AND job_id IS NULL))
);
CREATE INDEX stream_sources_kind_key ON stream_sources (kind, source_key);
CREATE INDEX stream_sources_job ON stream_sources (job_id);

-- This database's identity: one row, made on the first start. A Usenet
-- post-list blob records the id of the database that wrote it. The layout
-- reconcile (crates/acquisition/src/layout_reconcile.rs) deletes a blob of this
-- database that no file uses any more, and adopts a blob of another database
-- (one recreated by a reset) by adding its file back.
CREATE TABLE database_instance (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    id  TEXT NOT NULL
);
