-- OIDC token signing keys. Only the public half is stored here (as a JWK);
-- the private key is a file under <data dir>/oidc/, so a database read cannot
-- sign a token. retired_at is set when a newer key takes over; a retired key
-- stays published until every token it signed has expired.

CREATE TABLE oidc_signing_keys (
	kid        TEXT PRIMARY KEY,
	alg        TEXT NOT NULL,
	public_jwk TEXT NOT NULL,
	created_at BIGINT NOT NULL,
	retired_at BIGINT
);
