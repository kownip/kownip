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
