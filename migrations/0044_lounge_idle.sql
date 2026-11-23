-- Lounge rooms without a title: item_id and file_id become nullable. A room
-- with no title is Idle and holds neither. SQLite cannot drop a NOT NULL, so
-- the tables are rebuilt (the same statements run on Postgres). The children
-- go first so dropping the parent cannot cascade over saved rows.

CREATE TABLE lounges_new (
	id             TEXT PRIMARY KEY,
	code           TEXT NOT NULL UNIQUE,
	host_user_id   TEXT NOT NULL,
	item_id        TEXT,
	file_id        TEXT,
	duration_ms    BIGINT NOT NULL,
	settings       TEXT NOT NULL,
	phase          TEXT NOT NULL,
	position_ms    BIGINT NOT NULL,
	anchor_ms      BIGINT NOT NULL,
	rev            BIGINT NOT NULL,
	created_at     BIGINT NOT NULL,
	last_active_at BIGINT NOT NULL
);

INSERT INTO lounges_new (id, code, host_user_id, item_id, file_id, duration_ms, settings, phase,
	position_ms, anchor_ms, rev, created_at, last_active_at)
SELECT id, code, host_user_id, item_id, file_id, duration_ms, settings, phase,
	position_ms, anchor_ms, rev, created_at, last_active_at
FROM lounges;

CREATE TABLE lounge_members_new (
	lounge_id TEXT NOT NULL REFERENCES lounges_new (id) ON DELETE CASCADE,
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	name      TEXT NOT NULL,
	joined_at BIGINT NOT NULL,
	PRIMARY KEY (lounge_id, user_id),
	UNIQUE (user_id)
);
INSERT INTO lounge_members_new (lounge_id, user_id, name, joined_at)
SELECT lounge_id, user_id, name, joined_at FROM lounge_members;

CREATE TABLE lounge_invites_new (
	lounge_id TEXT NOT NULL REFERENCES lounges_new (id) ON DELETE CASCADE,
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	PRIMARY KEY (lounge_id, user_id)
);
INSERT INTO lounge_invites_new (lounge_id, user_id)
SELECT lounge_id, user_id FROM lounge_invites;

CREATE TABLE lounge_passes_new (
	lounge_id TEXT NOT NULL REFERENCES lounges_new (id) ON DELETE CASCADE,
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	PRIMARY KEY (lounge_id, user_id)
);
INSERT INTO lounge_passes_new (lounge_id, user_id)
SELECT lounge_id, user_id FROM lounge_passes;

DROP TABLE lounge_members;
DROP TABLE lounge_invites;
DROP TABLE lounge_passes;
DROP TABLE lounges;

ALTER TABLE lounges_new RENAME TO lounges;
ALTER TABLE lounge_members_new RENAME TO lounge_members;
ALTER TABLE lounge_invites_new RENAME TO lounge_invites;
ALTER TABLE lounge_passes_new RENAME TO lounge_passes;

CREATE INDEX lounges_last_active ON lounges (last_active_at);
