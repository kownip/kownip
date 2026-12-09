-- The player that saved the position and its save counter, so a save that
-- arrives late does not replace a newer one. NULL when the save had no order.
ALTER TABLE watch_progress ADD COLUMN player_id TEXT;
ALTER TABLE watch_progress ADD COLUMN player_seq BIGINT;
