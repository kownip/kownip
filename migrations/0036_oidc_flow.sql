-- The OIDC sign-in flow: pending authorize requests waiting for the web app
-- (interactions), what each user agreed to share with each app (consents),
-- and one-time authorization codes (only their hash is stored).

CREATE TABLE oidc_interactions (
	id             TEXT PRIMARY KEY,
	client_id      TEXT NOT NULL,
	redirect_uri   TEXT NOT NULL,
	scope          TEXT NOT NULL,
	state          TEXT,
	nonce          TEXT,
	code_challenge TEXT,
	response_mode  TEXT NOT NULL,
	force_login    BOOLEAN NOT NULL,
	force_consent  BOOLEAN NOT NULL,
	created_at     BIGINT NOT NULL,
	expires_at     BIGINT NOT NULL
);

CREATE TABLE oidc_consents (
	user_id      TEXT NOT NULL,
	client_id    TEXT NOT NULL,
	scope        TEXT NOT NULL,
	granted_at   BIGINT NOT NULL,
	last_used_at BIGINT NOT NULL,
	PRIMARY KEY (user_id, client_id)
);

CREATE TABLE oidc_auth_codes (
	code_hash      TEXT PRIMARY KEY,
	client_id      TEXT NOT NULL,
	user_id        TEXT NOT NULL,
	redirect_uri   TEXT NOT NULL,
	scope          TEXT NOT NULL,
	nonce          TEXT,
	code_challenge TEXT,
	auth_time      BIGINT NOT NULL,
	created_at     BIGINT NOT NULL,
	expires_at     BIGINT NOT NULL,
	used_at        BIGINT
);
