-- The stored acquisition defaults: one row. Before this, a title or request
-- that named no profile used the first profile by name, and a request that
-- named no library used the first library of its kind by name, so renaming a
-- profile or a library changed what they used.
--
-- `profile_id`: the profile a title or request uses when it names none and its
-- library has no default (`library_profiles`). NULL only when there is no
-- profile. A profile that is the default cannot be deleted without a
-- replacement (the API refuses it; the foreign key keeps it so).
-- `movies_library_id`, `shows_library_id`: the library a request for a film or
-- a series goes into when it names none. NULL: no default; a request then needs
-- a library, unless only one library of that kind is open to the requester.
CREATE TABLE acquisition_defaults (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    profile_id TEXT REFERENCES quality_profiles (id),
    movies_library_id TEXT REFERENCES libraries (id) ON DELETE SET NULL,
    shows_library_id TEXT REFERENCES libraries (id) ON DELETE SET NULL
);

-- A server keeps what it used before: the first profile and the first library
-- of each kind by name.
INSERT INTO acquisition_defaults (id, profile_id, movies_library_id, shows_library_id)
SELECT 1,
    (SELECT id FROM quality_profiles ORDER BY name_key, id LIMIT 1),
    (SELECT id FROM libraries WHERE kind = 'movies' ORDER BY LOWER(name), id LIMIT 1),
    (SELECT id FROM libraries WHERE kind = 'shows' ORDER BY LOWER(name), id LIMIT 1);

-- The download client category a grab was sent with. Polling looks for the
-- grab in that category, so a change of the client's category does not lose
-- open downloads. NULL for grabs from before this column: they use the
-- client's current category.
ALTER TABLE grabs ADD COLUMN category TEXT;
