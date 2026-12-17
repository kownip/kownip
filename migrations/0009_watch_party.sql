-- Watch Together is now Watch Party. The tables of a room and the library
-- sharing switch take the new name; every row stays, and the foreign keys
-- follow the renamed tables.
ALTER TABLE watch_together_rooms RENAME TO watch_party_rooms;
ALTER TABLE watch_together_members RENAME TO watch_party_members;
ALTER TABLE watch_together_invites RENAME TO watch_party_invites;
ALTER TABLE watch_together_passes RENAME TO watch_party_passes;
ALTER TABLE watch_together_queue RENAME TO watch_party_queue;
ALTER TABLE watch_together_history RENAME TO watch_party_history;

ALTER TABLE libraries RENAME COLUMN watch_together_sharing TO watch_party_sharing;

-- An index keeps its name through a table rename, and SQLite cannot rename one.
DROP INDEX watch_together_rooms_last_active;
CREATE INDEX watch_party_rooms_last_active ON watch_party_rooms (last_active_at);
