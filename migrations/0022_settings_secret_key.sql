-- The stored TMDB key moves to the setting's new name. Other rows keep their
-- old names: moss moves them into settings.toml at the next start and removes
-- them from this table.
UPDATE settings SET key = 'KOWNIP_METADATA_TMDB_API_KEY' WHERE key = 'MOSS_TMDB_API_KEY';
