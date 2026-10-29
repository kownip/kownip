-- Local accounts: users, their password credentials and their login sessions.
-- A session stores only the hash of the token handed to the client, so a
-- database read cannot mint a login. Portable between SQLite and Postgres:
-- ids as TEXT, times as epoch milliseconds, flags as BOOLEAN.

CREATE TABLE users (
	id           TEXT PRIMARY KEY,
	username     TEXT NOT NULL UNIQUE,
	display_name TEXT NOT NULL,
	is_admin     BOOLEAN NOT NULL DEFAULT FALSE,
	disabled     BOOLEAN NOT NULL DEFAULT FALSE,
	created_at   BIGINT NOT NULL,
	updated_at   BIGINT NOT NULL
);

CREATE TABLE credentials (
	user_id       TEXT PRIMARY KEY,
	password_hash TEXT NOT NULL,
	updated_at    BIGINT NOT NULL
);

CREATE TABLE auth_sessions (
	id           TEXT PRIMARY KEY,
	user_id      TEXT NOT NULL,
	token_hash   TEXT NOT NULL UNIQUE,
	created_at   BIGINT NOT NULL,
	last_seen_at BIGINT NOT NULL,
	expires_at   BIGINT NOT NULL,
	revoked_at   BIGINT
);
CREATE INDEX auth_sessions_user_id ON auth_sessions (user_id);
