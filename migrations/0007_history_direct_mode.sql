-- A direct-play session (mode `direct`, the file sent as it is) gets its history
-- row. The baseline's CHECK allowed only `remux` and `transcode`, so the
-- recorder's every write of such a session failed. Every row stays.
--
-- Postgres named the column's CHECK `playback_history_mode_check`; it is
-- replaced in place. SQLite cannot change a CHECK, so the table is rebuilt:
-- created again with the wider CHECK, filled, the old one dropped, the new one
-- renamed, and its indexes created again. No table references it and it has no
-- triggers.
-- @postgres
ALTER TABLE playback_history DROP CONSTRAINT playback_history_mode_check;
ALTER TABLE playback_history ADD CONSTRAINT playback_history_mode_check
	CHECK (mode IN ('direct', 'remux', 'transcode'));
-- @end
-- @sqlite
CREATE TABLE playback_history_new (
	session_id        TEXT PRIMARY KEY,
	user_id           TEXT NOT NULL,
	owner_kind        TEXT NOT NULL CHECK (owner_kind IN ('movie', 'episode')),
	owner_id          TEXT NOT NULL,
	series_id         TEXT,
	library_id        TEXT NOT NULL,
	file_id           TEXT NOT NULL,
	client_name       TEXT NOT NULL,
	mode              TEXT NOT NULL CHECK (mode IN ('direct', 'remux', 'transcode')),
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
	end_reason        TEXT NOT NULL DEFAULT '' CHECK (end_reason IN
		('', 'stopped', 'idle', 'expired', 'replaced', 'crashed')),
	play_method       TEXT NOT NULL DEFAULT '',
	client_version    TEXT NOT NULL DEFAULT '',
	client_ip         TEXT NOT NULL DEFAULT '',
	remote            BOOLEAN NOT NULL DEFAULT FALSE,
	encoder_kind      TEXT NOT NULL DEFAULT '',
	encoder           TEXT NOT NULL DEFAULT '',
	tone_mapped       BOOLEAN NOT NULL DEFAULT FALSE,
	subtitle_delivery TEXT NOT NULL DEFAULT 'none',
	burned_subtitle_format TEXT NOT NULL DEFAULT '',
	out_video_codec   TEXT NOT NULL DEFAULT '',
	out_width         INTEGER NOT NULL DEFAULT 0,
	out_height        INTEGER NOT NULL DEFAULT 0,
	audio_language    TEXT NOT NULL DEFAULT '',
	audio_action      TEXT NOT NULL DEFAULT '',
	audio_channels    INTEGER NOT NULL DEFAULT 0,
	start_saved_at          BIGINT,
	start_saved_position_ms BIGINT NOT NULL DEFAULT 0,
	start_saved_duration_ms BIGINT NOT NULL DEFAULT 0,
	start_saved_watched     BOOLEAN NOT NULL DEFAULT FALSE
);
INSERT INTO playback_history_new (
	session_id, user_id, owner_kind, owner_id, series_id, library_id,
	file_id, client_name, mode, transcode_reason, video_codec, video_width,
	video_height, duration_ms, started_at, last_seen_at, ended_at, start_position_ms,
	end_position_ms, watch_ms, completed, bytes, end_reason, play_method,
	client_version, client_ip, remote, encoder_kind, encoder, tone_mapped,
	subtitle_delivery, burned_subtitle_format, out_video_codec, out_width, out_height, audio_language,
	audio_action, audio_channels, start_saved_at, start_saved_position_ms, start_saved_duration_ms, start_saved_watched
)
SELECT
	session_id, user_id, owner_kind, owner_id, series_id, library_id,
	file_id, client_name, mode, transcode_reason, video_codec, video_width,
	video_height, duration_ms, started_at, last_seen_at, ended_at, start_position_ms,
	end_position_ms, watch_ms, completed, bytes, end_reason, play_method,
	client_version, client_ip, remote, encoder_kind, encoder, tone_mapped,
	subtitle_delivery, burned_subtitle_format, out_video_codec, out_width, out_height, audio_language,
	audio_action, audio_channels, start_saved_at, start_saved_position_ms, start_saved_duration_ms, start_saved_watched
FROM playback_history;
DROP TABLE playback_history;
ALTER TABLE playback_history_new RENAME TO playback_history;
-- The insights read a range of start times, for everyone or for one user.
CREATE INDEX playback_history_started ON playback_history (started_at);
CREATE INDEX playback_history_user_started ON playback_history (user_id, started_at);
-- "Never started" asks whether a movie or a show has any row.
CREATE INDEX playback_history_owner ON playback_history (owner_id);
CREATE INDEX playback_history_series ON playback_history (series_id);
-- @end
