-- Size limits the administrator changed, per quality, in MB per minute of
-- runtime. A quality with no row here has its built-in limits. A NULL
-- preferred size or maximum means none.
CREATE TABLE quality_sizes (
    quality TEXT PRIMARY KEY,
    min_mb DOUBLE PRECISION NOT NULL,
    preferred_mb DOUBLE PRECISION,
    max_mb DOUBLE PRECISION
);

-- Quality profiles. `body` is the profile as JSON (items, cutoff, upgrade
-- switch, format scores). `name_key` is the lower-case name: it is unique.
CREATE TABLE quality_profiles (
    id TEXT PRIMARY KEY,
    name_key TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
