CREATE TABLE people (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    name TEXT NOT NULL,
    original_name TEXT NOT NULL,
    gender INTEGER NOT NULL,
    known_for_department TEXT NOT NULL,
    popularity DOUBLE PRECISION NOT NULL,
    profile_path TEXT NOT NULL,
    UNIQUE (provider, provider_id)
);

CREATE TABLE credits (
    id TEXT PRIMARY KEY,
    owner_kind TEXT NOT NULL CHECK (owner_kind IN ('movie', 'series', 'season', 'episode')),
    owner_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    person_id TEXT NOT NULL REFERENCES people(id),
    provider_credit_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('cast', 'crew')),
    character_name TEXT NOT NULL,
    department TEXT NOT NULL,
    job TEXT NOT NULL,
    billing_order INTEGER,
    episode_count INTEGER NOT NULL
);
CREATE INDEX credits_owner ON credits (owner_kind, owner_id, kind, billing_order);
CREATE INDEX credits_person ON credits (person_id);

-- Libraries present at upgrade need one complete metadata refresh. A row is
-- removed only after its persistent scheduler job has been enqueued.
CREATE TABLE credits_backfill_pending (library_id TEXT PRIMARY KEY REFERENCES libraries(id) ON DELETE CASCADE);
INSERT INTO credits_backfill_pending (library_id) SELECT id FROM libraries;
