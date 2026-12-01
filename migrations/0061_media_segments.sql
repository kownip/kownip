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
