-- Per-user monotonic progress revision, retained when the last progress row is deleted.
CREATE TABLE progress_revisions (
    user_id TEXT PRIMARY KEY,
    revision BIGINT NOT NULL
);
