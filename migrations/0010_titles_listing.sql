-- Titles across libraries (KOW request 24). movies.added_at and series.added_at
-- already exist and are set on insert, so the "Just added" order needs no new
-- column and no backfill.
--
-- rating is the numeric score the title sorts by (the provider's value, see
-- ratingScore in catalog). ratings stays the full JSON list. Rows written before
-- this migration get it from the startup backfill, not from SQL, because the
-- JSON differs between SQLite and Postgres.
ALTER TABLE movies ADD COLUMN rating DOUBLE PRECISION;
ALTER TABLE series ADD COLUMN rating DOUBLE PRECISION;

-- Tags for titles. Read support only: nothing writes this table yet, so it
-- stays empty until a write path exists. added_at copies the title's added_at
-- so a tag filter can walk (tag, added_at) in order. A row whose title is gone
-- is ignored by the reads, which join through the title tables.
CREATE TABLE title_tags (
	title_kind TEXT NOT NULL CHECK (title_kind IN ('movie', 'series')),
	title_id   TEXT NOT NULL,
	tag        TEXT NOT NULL,
	added_at   BIGINT NOT NULL,
	PRIMARY KEY (title_kind, title_id, tag)
);
CREATE INDEX title_tags_tag_added ON title_tags (tag, added_at, title_id);

-- Index per sort (global and per library), and per sort for year, the filter
-- that can match a large share of the catalog. Each sort key is the expression
-- the list orders by, with the id as the tie breaker, so an index walk stops at
-- the page size. Empty release dates and missing ratings are COALESCEd so
-- keyset paging never meets NULL. Collections hold few titles, so a collection
-- filter sorts its members in memory; genre and tag are matched on the sort
-- index (see catalog/titles_list.go).
CREATE INDEX movies_added ON movies (added_at, id);
CREATE INDEX movies_library_added ON movies (library_id, added_at, id);
CREATE INDEX movies_release ON movies ((COALESCE(release_date, '')) DESC, id DESC);
CREATE INDEX movies_library_release ON movies (library_id, (COALESCE(release_date, '')) DESC, id DESC);
CREATE INDEX movies_rating ON movies ((COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX movies_library_rating ON movies (library_id, (COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX movies_title ON movies (sort_title, id);
CREATE INDEX movies_library_title ON movies (library_id, sort_title, id);
CREATE INDEX movies_year_added ON movies (year, added_at, id);
CREATE INDEX movies_year_release ON movies (year, (COALESCE(release_date, '')) DESC, id DESC);
CREATE INDEX movies_year_rating ON movies (year, (COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX movies_year_title ON movies (year, sort_title, id);
CREATE INDEX movies_collection_added ON movies (collection_id, added_at, id);

CREATE INDEX series_added ON series (added_at, id);
CREATE INDEX series_library_added ON series (library_id, added_at, id);
CREATE INDEX series_release ON series ((COALESCE(first_air_date, '')) DESC, id DESC);
CREATE INDEX series_library_release ON series (library_id, (COALESCE(first_air_date, '')) DESC, id DESC);
CREATE INDEX series_rating ON series ((COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX series_library_rating ON series (library_id, (COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX series_title ON series (sort_title, id);
CREATE INDEX series_library_title ON series (library_id, sort_title, id);
CREATE INDEX series_year_added ON series (year, added_at, id);
CREATE INDEX series_year_release ON series (year, (COALESCE(first_air_date, '')) DESC, id DESC);
CREATE INDEX series_year_rating ON series (year, (COALESCE(rating, -1)) DESC, id DESC);
CREATE INDEX series_year_title ON series (year, sort_title, id);
