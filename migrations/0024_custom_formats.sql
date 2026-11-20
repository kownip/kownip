-- Custom formats: a name plus conditions on a release. `body` is the format
-- as JSON (name and conditions). `name_key` is the lower-case name: it is
-- unique. A profile's score for a format is in the profile's own body.
CREATE TABLE custom_formats (
    id TEXT PRIMARY KEY,
    name_key TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
