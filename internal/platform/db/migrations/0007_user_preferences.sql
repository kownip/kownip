-- Per-user preferences that follow the person across devices, such as the
-- subtitle style. One row per user and key; the value is a JSON document that
-- moss stores and returns without reading inside it. The set of keys moss
-- accepts, and the size limit, live in internal/accounts/preferences.
-- Portable between SQLite and Postgres: TEXT keys and values, epoch
-- milliseconds for the timestamp.

CREATE TABLE user_preferences (
	user_id    TEXT NOT NULL,
	key        TEXT NOT NULL,
	value      TEXT NOT NULL,
	updated_at BIGINT NOT NULL,
	PRIMARY KEY (user_id, key)
);
