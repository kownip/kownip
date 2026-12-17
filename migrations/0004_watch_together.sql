-- Lounge Rooms is now Watch Together. The tables of a room, their room column
-- and the library sharing switch take the new names; every row stays. A rename
-- keeps the foreign keys: the members, invites, passes, queue and history still
-- go with their room, and a member still goes with their user.
ALTER TABLE lounges RENAME TO watch_together_rooms;
ALTER TABLE lounge_members RENAME TO watch_together_members;
ALTER TABLE lounge_invites RENAME TO watch_together_invites;
ALTER TABLE lounge_passes RENAME TO watch_together_passes;
ALTER TABLE lounge_queue RENAME TO watch_together_queue;
ALTER TABLE lounge_history RENAME TO watch_together_history;

ALTER TABLE watch_together_members RENAME COLUMN lounge_id TO room_id;
ALTER TABLE watch_together_invites RENAME COLUMN lounge_id TO room_id;
ALTER TABLE watch_together_passes RENAME COLUMN lounge_id TO room_id;
ALTER TABLE watch_together_queue RENAME COLUMN lounge_id TO room_id;
ALTER TABLE watch_together_history RENAME COLUMN lounge_id TO room_id;

ALTER TABLE libraries RENAME COLUMN lounge_sharing TO watch_together_sharing;

-- An index keeps its name through a table rename, and SQLite cannot rename one.
DROP INDEX lounges_last_active;
CREATE INDEX watch_together_rooms_last_active ON watch_together_rooms (last_active_at);
