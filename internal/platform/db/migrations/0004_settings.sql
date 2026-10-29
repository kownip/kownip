-- Runtime settings changed through the settings API. A row beats the matching
-- MOSS_* environment variable; removing the row falls back to the environment
-- or the default. Values are stored in their canonical text form, so the table
-- does not need a type per setting.
-- Portable between SQLite and Postgres: TEXT keys and values, epoch
-- milliseconds for the timestamp.

CREATE TABLE settings (
	key        TEXT PRIMARY KEY,
	value      TEXT NOT NULL,
	updated_at BIGINT NOT NULL
);
