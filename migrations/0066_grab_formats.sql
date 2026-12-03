-- The custom formats (JSON array of {name, score}) and the audio languages
-- (JSON array of language names) a release was grabbed with. Grabs made
-- before these columns have none.
ALTER TABLE grabs ADD COLUMN custom_formats TEXT NOT NULL DEFAULT '[]';
ALTER TABLE grabs ADD COLUMN languages TEXT NOT NULL DEFAULT '[]';
