-- One-time login codes an administrator creates for a user. Only the SHA-256
-- of a code is stored, so a database read cannot sign anyone in. A code is
-- used once (used_at) and expires (expires_at). Portable between SQLite and
-- Postgres.

CREATE TABLE login_codes (
	id         TEXT PRIMARY KEY,
	user_id    TEXT NOT NULL,
	code_hash  TEXT NOT NULL UNIQUE,
	created_by TEXT NOT NULL,
	created_at BIGINT NOT NULL,
	expires_at BIGINT NOT NULL,
	used_at    BIGINT
);
CREATE INDEX login_codes_user_id ON login_codes (user_id);
