-- The quality profile a request uses for a library when it names none.
CREATE TABLE library_profiles (
    library_id TEXT PRIMARY KEY REFERENCES libraries (id) ON DELETE CASCADE,
    profile_id TEXT NOT NULL REFERENCES quality_profiles (id) ON DELETE CASCADE
);
