ALTER TABLE episodes ADD COLUMN has_file BOOLEAN NOT NULL DEFAULT FALSE;

UPDATE episodes SET has_file = TRUE WHERE EXISTS (
	SELECT 1 FROM video_files f
	WHERE f.owner_kind = 'episode' AND f.owner_id = episodes.id AND f.removed_at IS NULL
);

CREATE INDEX episodes_season_has_file ON episodes (season_id, has_file);
