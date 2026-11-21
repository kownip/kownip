-- Lounge rooms: a saved room, so it survives a restart. A room is one row; its
-- members, invites and room passes hang off it and go with it. A user is in at
-- most one room. Portable between SQLite and Postgres: ids as TEXT, times as
-- epoch milliseconds, settings as JSON text.

CREATE TABLE lounges (
	id             TEXT PRIMARY KEY,
	code           TEXT NOT NULL UNIQUE,
	host_user_id   TEXT NOT NULL,
	item_id        TEXT NOT NULL,
	file_id        TEXT NOT NULL,
	duration_ms    BIGINT NOT NULL,
	settings       TEXT NOT NULL,
	phase          TEXT NOT NULL,
	position_ms    BIGINT NOT NULL,
	anchor_ms      BIGINT NOT NULL,
	rev            BIGINT NOT NULL,
	created_at     BIGINT NOT NULL,
	last_active_at BIGINT NOT NULL
);

CREATE INDEX lounges_last_active ON lounges (last_active_at);

CREATE TABLE lounge_members (
	lounge_id TEXT NOT NULL REFERENCES lounges (id) ON DELETE CASCADE,
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	name      TEXT NOT NULL,
	joined_at BIGINT NOT NULL,
	PRIMARY KEY (lounge_id, user_id),
	UNIQUE (user_id)
);

CREATE TABLE lounge_invites (
	lounge_id TEXT NOT NULL REFERENCES lounges (id) ON DELETE CASCADE,
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	PRIMARY KEY (lounge_id, user_id)
);

CREATE TABLE lounge_passes (
	lounge_id TEXT NOT NULL REFERENCES lounges (id) ON DELETE CASCADE,
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	PRIMARY KEY (lounge_id, user_id)
);
