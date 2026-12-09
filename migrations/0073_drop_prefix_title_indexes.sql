-- movies_library_sort (library_id, sort_title) and series_library_sort are
-- prefixes of movies_library_title / series_library_title (library_id,
-- sort_title, id). Every query the short index served is served by the long
-- one, so the short ones only cost writes and disk.
DROP INDEX IF EXISTS movies_library_sort;
DROP INDEX IF EXISTS series_library_sort;
