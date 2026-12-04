-- One-off start-up fix-ups are gone (optimizations M-C1): the credits
-- backfill queue and the title-art move marker are no longer read.
DROP TABLE IF EXISTS credits_backfill_pending;
DELETE FROM settings WHERE key = 'migration.title_art_on_metadata';
