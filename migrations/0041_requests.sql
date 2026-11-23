-- Requests: someone asked for a film, or episodes of a season. `metadata_id`
-- is the titles_metadata row (a film or a series). `episodes` is a JSON
-- array of episode numbers; NULL or empty with a season asks for the whole
-- season. `state`: pending (waits for an administrator), wanted (searching),
-- grabbed (a download is open; `grab_id`), available (imported), declined,
-- cancelled.
CREATE TABLE requests (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    metadata_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    library_id TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    season INTEGER,
    episodes TEXT,
    state TEXT NOT NULL,
    reason TEXT,
    grab_id TEXT,
    approved_by TEXT,
    searched_at BIGINT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
CREATE INDEX requests_state ON requests (state);
CREATE INDEX requests_user ON requests (user_id);
CREATE INDEX requests_grab ON requests (grab_id);
