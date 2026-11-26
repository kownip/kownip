-- Request options (T8). A permission is a row per user; admins hold every
-- permission without a row. No foreign keys, as with user_roles: reads join
-- on users, so rows of a deleted user are ignored. A request keeps the
-- options its creator picked as JSON (tags, folder, client pin, monitor,
-- search). Portable between SQLite and Postgres.

CREATE TABLE user_permissions (
	user_id    TEXT NOT NULL,
	permission TEXT NOT NULL,
	PRIMARY KEY (user_id, permission)
);

ALTER TABLE requests ADD COLUMN options TEXT;
