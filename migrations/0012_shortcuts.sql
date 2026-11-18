-- Shortcuts (KOW request 24, step 4): a user's saved title filters, shown as
-- rows. Stored by moss, not in user_preferences, so every client sees the same
-- list. filter is the JSON object of the title filter parameters; the HTTP
-- layer validates it before it is written. Deleting a user deletes theirs.
CREATE TABLE shortcuts (
	id         TEXT PRIMARY KEY,
	user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	name       TEXT NOT NULL,
	filter     TEXT NOT NULL,
	pinned     BOOLEAN NOT NULL DEFAULT FALSE,
	position   INTEGER NOT NULL DEFAULT 0,
	created_at BIGINT NOT NULL,
	updated_at BIGINT NOT NULL
);
CREATE INDEX shortcuts_user_position ON shortcuts (user_id, position, id);
