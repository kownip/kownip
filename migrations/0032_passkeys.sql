-- Passkeys (WebAuthn credentials) for signing in without a password.
-- passkey_users holds each user's WebAuthn user handle: a random UUID, not the
-- moss user id, so the id never leaves the server inside an authenticator.
-- passkeys.passkey is the webauthn-rs Passkey as JSON (public key, counter,
-- backup flags); it holds no secret. Portable between SQLite and Postgres.

CREATE TABLE passkey_users (
	user_id    TEXT PRIMARY KEY,
	handle     TEXT NOT NULL UNIQUE,
	created_at BIGINT NOT NULL
);

CREATE TABLE passkeys (
	id            TEXT PRIMARY KEY,
	user_id       TEXT NOT NULL,
	name          TEXT NOT NULL,
	credential_id TEXT NOT NULL UNIQUE,
	passkey       TEXT NOT NULL,
	created_at    BIGINT NOT NULL,
	last_used_at  BIGINT
);
CREATE INDEX passkeys_user_id ON passkeys (user_id);
