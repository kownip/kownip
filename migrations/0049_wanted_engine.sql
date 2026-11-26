-- The wanted engine (design: docs/title-management.md, section 3).

-- A film's release dates by kind, from the provider (TMDB release_dates): the
-- earliest theatrical, digital and physical date over every country, ISO
-- dates. NULL when the provider lists none. `minimum_availability` is checked
-- against them; `release_date` stands in for an unknown theatrical date.
ALTER TABLE movies ADD COLUMN in_cinemas_date TEXT;
ALTER TABLE movies ADD COLUMN digital_release_date TEXT;
ALTER TABLE movies ADD COLUMN physical_release_date TEXT;

-- The RSS feed check: per indexer, the newest publish time (milliseconds) it
-- has read, so the next check skips older items, and when it last read.
CREATE TABLE indexer_rss (
    indexer_id TEXT PRIMARY KEY REFERENCES indexers (id) ON DELETE CASCADE,
    last_published BIGINT,
    read_at BIGINT NOT NULL
);
