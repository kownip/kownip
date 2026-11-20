-- Titles the administrator gave to qualities, for file naming. A quality
-- with no row here uses its own name as its title.
CREATE TABLE quality_titles (
    quality TEXT PRIMARY KEY,
    title TEXT NOT NULL
);
