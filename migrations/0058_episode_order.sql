-- How a series numbers its episodes. `seasons`: the aired seasons (the TVDB
-- aired order when TVDB knows the series, else a TMDB episode group that
-- splits a season TMDB folds into one, else the TMDB season list).
-- `absolute`: one season 1 with every numbered episode in order. A change
-- moves the episode rows in place (watch state, files and flags stay with
-- the row).
ALTER TABLE series ADD COLUMN episode_order TEXT NOT NULL DEFAULT 'seasons'
	CHECK (episode_order IN ('seasons', 'absolute'));

-- The episode's place in the other order: in `seasons` order its place in
-- the absolute list (season 1), in `absolute` order its aired season and
-- number. Release matching and import accept either. NULL for specials and
-- for rows no guide places.
ALTER TABLE episodes ADD COLUMN alt_season INTEGER;
ALTER TABLE episodes ADD COLUMN alt_number INTEGER;
