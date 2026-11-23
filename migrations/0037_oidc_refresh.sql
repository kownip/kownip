-- OIDC refresh tokens (only their hash is stored) and the family each one
-- belongs to. A family is every refresh token descended from one
-- authorization code; revoking the family revokes them all and also the
-- access tokens issued from them. A rotated token stays usable for a short
-- grace window so a retried refresh does not sign the app out.

CREATE TABLE oidc_refresh_tokens (
	id          TEXT PRIMARY KEY,
	token_hash  TEXT NOT NULL UNIQUE,
	family_id   TEXT NOT NULL,
	client_id   TEXT NOT NULL,
	user_id     TEXT NOT NULL,
	scope       TEXT NOT NULL,
	auth_time   BIGINT NOT NULL,
	created_at  BIGINT NOT NULL,
	expires_at  BIGINT NOT NULL,
	rotated_at  BIGINT,
	revoked_at  BIGINT
);
CREATE INDEX oidc_refresh_tokens_family ON oidc_refresh_tokens (family_id);
CREATE INDEX oidc_refresh_tokens_user ON oidc_refresh_tokens (user_id, client_id);

ALTER TABLE oidc_auth_codes ADD COLUMN family_id TEXT;
