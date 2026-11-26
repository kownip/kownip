-- Title management (design: docs/title-management.md, section 1). Everything the
-- items T1 to T6 need is here, so they add no further migration. Schemas are not
-- final, so there is no backfill beyond the defaults: every title starts
-- unmonitored.

-- Monitoring. A flag on films, series, seasons and episodes. An episode is
-- searched only when it, its season and its series are all monitored.
-- profile_id NULL means the library default, else the first profile by name (as
-- for requests). searched_at is when the wanted search last looked for the item.
ALTER TABLE movies ADD COLUMN monitored BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE movies ADD COLUMN profile_id TEXT;
ALTER TABLE movies ADD COLUMN minimum_availability TEXT NOT NULL DEFAULT 'released'
	CHECK (minimum_availability IN ('announced', 'in_cinemas', 'released'));
ALTER TABLE movies ADD COLUMN searched_at BIGINT;

ALTER TABLE series ADD COLUMN monitored BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE series ADD COLUMN profile_id TEXT;
ALTER TABLE series ADD COLUMN series_type TEXT NOT NULL DEFAULT 'standard'
	CHECK (series_type IN ('standard', 'daily', 'anime'));
ALTER TABLE series ADD COLUMN monitor_new_seasons TEXT NOT NULL DEFAULT 'all'
	CHECK (monitor_new_seasons IN ('all', 'none'));

ALTER TABLE seasons ADD COLUMN monitored BOOLEAN NOT NULL DEFAULT FALSE;

ALTER TABLE episodes ADD COLUMN monitored BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE episodes ADD COLUMN searched_at BIGINT;

-- The quality of a file: a quality key from src/release/, the languages as a
-- JSON array, the release group, and where they came from (`release`: the
-- grabbed release name; `name`: the file name; `manual`: set by an
-- administrator, never overwritten).
ALTER TABLE video_files ADD COLUMN quality TEXT;
ALTER TABLE video_files ADD COLUMN languages TEXT;
ALTER TABLE video_files ADD COLUMN release_group TEXT;
ALTER TABLE video_files ADD COLUMN quality_source TEXT
	CHECK (quality_source IN ('release', 'name', 'manual'));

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
	PRIMARY KEY (library_id, rel_path)
);
