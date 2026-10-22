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
	PRIMARY KEY (user_id, owner_kind, owner_id)
);

CREATE INDEX watch_progress_continue ON watch_progress (user_id, updated_at);
