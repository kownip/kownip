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
