-- Roles and library access. A role groups users; a grant says a role, or one
-- user directly, may see a library. No foreign keys: rows are cleaned up by the
-- code that deletes their owner, as with watch_progress. Portable between
-- SQLite and Postgres.

CREATE TABLE roles (
	id         TEXT PRIMARY KEY,
	name       TEXT NOT NULL UNIQUE,
	created_at BIGINT NOT NULL
);

CREATE TABLE user_roles (
	user_id TEXT NOT NULL,
	role_id TEXT NOT NULL,
	PRIMARY KEY (user_id, role_id)
);

CREATE TABLE access_grants (
	principal_type TEXT NOT NULL CHECK (principal_type IN ('role', 'user')),
	principal_id   TEXT NOT NULL,
	scope_type     TEXT NOT NULL CHECK (scope_type IN ('library')),
	scope_id       TEXT NOT NULL,
	created_at     BIGINT NOT NULL,
	PRIMARY KEY (principal_type, principal_id, scope_type, scope_id)
);

CREATE INDEX access_grants_scope ON access_grants (scope_type, scope_id);
