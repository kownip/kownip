-- The queue of a Lounge room and the titles it played. A queue entry has an id
-- of its own, so a client can name it; `pos` is its place in the queue (0 plays
-- first). The history lists the titles the room played, the latest first
-- (`pos` 0), so a restart keeps what the room suggests.
CREATE TABLE lounge_queue (
	lounge_id TEXT NOT NULL REFERENCES lounges (id) ON DELETE CASCADE,
	pos       INTEGER NOT NULL,
	entry_id  BIGINT NOT NULL,
	item_id   TEXT NOT NULL,
	added_by  TEXT NOT NULL,
	PRIMARY KEY (lounge_id, pos)
);

CREATE TABLE lounge_history (
	lounge_id TEXT NOT NULL REFERENCES lounges (id) ON DELETE CASCADE,
	pos       INTEGER NOT NULL,
	item_id   TEXT NOT NULL,
	PRIMARY KEY (lounge_id, pos)
);
