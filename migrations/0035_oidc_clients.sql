-- Apps that sign in through moss (OIDC clients), their secrets (hashed) and
-- the roles allowed to use them (none listed = every user). Users gain an
-- email for the email claim. Portable between SQLite and Postgres.

CREATE TABLE oidc_clients (
	id                        TEXT PRIMARY KEY,
	name                      TEXT NOT NULL,
	redirect_uris             TEXT NOT NULL,
	post_logout_redirect_uris TEXT NOT NULL,
	is_public                 BOOLEAN NOT NULL,
	require_pkce              BOOLEAN NOT NULL,
	skip_consent              BOOLEAN NOT NULL,
	allow_http_redirects      BOOLEAN NOT NULL,
	access_token_ttl_s        BIGINT NOT NULL,
	refresh_token_ttl_s       BIGINT NOT NULL,
	created_at                BIGINT NOT NULL,
	updated_at                BIGINT NOT NULL
);

CREATE TABLE oidc_client_secrets (
	id           TEXT PRIMARY KEY,
	client_id    TEXT NOT NULL,
	secret_hash  TEXT NOT NULL UNIQUE,
	prefix       TEXT NOT NULL,
	created_at   BIGINT NOT NULL,
	last_used_at BIGINT
);
CREATE INDEX oidc_client_secrets_client_id ON oidc_client_secrets (client_id);

CREATE TABLE oidc_client_roles (
	client_id TEXT NOT NULL,
	role_id   TEXT NOT NULL,
	PRIMARY KEY (client_id, role_id)
);

ALTER TABLE users ADD COLUMN email TEXT;
ALTER TABLE users ADD COLUMN email_verified BOOLEAN NOT NULL DEFAULT FALSE;
CREATE UNIQUE INDEX users_email ON users (email);
