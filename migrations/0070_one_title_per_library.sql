-- A library holds one series and one film per metadata title (CT1). Imports
-- before ef3f9f6 could add a second row for a title already in the library.
-- Each such duplicate is merged into the oldest row (by added_at, then id)
-- of its library and title, then a unique index keeps it that way. The merge
-- below is a frozen copy of src/catalog/title_merge.sql as it was when this
-- migration was written; the runtime merge (a scan or a link that meets the
-- title) runs that file. Rows without a metadata link are not touched.

CREATE TEMP TABLE title_merge (
    kind    TEXT NOT NULL,
    drop_id TEXT NOT NULL,
    keep_id TEXT NOT NULL,
    PRIMARY KEY (kind, drop_id)
);

INSERT INTO title_merge (kind, drop_id, keep_id)
SELECT 'series', s.id, (SELECT k.id FROM series k
        WHERE k.library_id = s.library_id AND k.metadata_id = s.metadata_id
        ORDER BY k.added_at, k.id LIMIT 1)
    FROM series s WHERE s.metadata_id IS NOT NULL AND EXISTS (SELECT 1 FROM series o
        WHERE o.library_id = s.library_id AND o.metadata_id = s.metadata_id
        AND (o.added_at < s.added_at OR (o.added_at = s.added_at AND o.id < s.id)));
INSERT INTO title_merge (kind, drop_id, keep_id)
SELECT 'movie', s.id, (SELECT k.id FROM movies k
        WHERE k.library_id = s.library_id AND k.metadata_id = s.metadata_id
        ORDER BY k.added_at, k.id LIMIT 1)
    FROM movies s WHERE s.metadata_id IS NOT NULL AND EXISTS (SELECT 1 FROM movies o
        WHERE o.library_id = s.library_id AND o.metadata_id = s.metadata_id
        AND (o.added_at < s.added_at OR (o.added_at = s.added_at AND o.id < s.id)));

-- The libraries that change get a new stamp, so cached answers go stale.
UPDATE libraries SET updated_at = updated_at + 1 WHERE id IN (
    SELECT library_id FROM series WHERE id IN (SELECT drop_id FROM title_merge WHERE kind = 'series')
    UNION SELECT library_id FROM movies WHERE id IN (SELECT drop_id FROM title_merge WHERE kind = 'movie'));

-- The search index is derived from the catalog and indexed the dropped
-- rows: when anything merges, it is rebuilt at the next start.
CREATE TABLE IF NOT EXISTS search_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
DELETE FROM search_meta WHERE key = 'schema_version' AND EXISTS (SELECT 1 FROM title_merge);

-- ---- frozen copy of src/catalog/title_merge.sql ----
-- Seasons: a dropped season goes into the kept series' season of the same
-- number; when the kept series has none, the dropped season with the
-- smallest id of that number becomes it and the others go into it.
INSERT INTO title_merge (kind, drop_id, keep_id)
SELECT 'season', x.drop_id, x.keep_id FROM (
    SELECT d.id AS drop_id, COALESCE(
        (SELECT k.id FROM seasons k WHERE k.series_id = m.keep_id AND k.number = d.number),
        (SELECT MIN(o.id) FROM seasons o
            JOIN title_merge m2 ON m2.kind = 'series' AND m2.drop_id = o.series_id
            WHERE m2.keep_id = m.keep_id AND o.number = d.number)) AS keep_id
    FROM title_merge m JOIN seasons d ON d.series_id = m.drop_id
    WHERE m.kind = 'series') x
WHERE x.keep_id <> x.drop_id;

-- Episodes of a merged season: the same rule inside the season they go to.
INSERT INTO title_merge (kind, drop_id, keep_id)
SELECT 'episode', x.drop_id, x.keep_id FROM (
    SELECT e.id AS drop_id, COALESCE(
        (SELECT o.id FROM episodes o WHERE o.season_id = t.keep_id AND o.number = e.number),
        (SELECT MIN(o.id) FROM episodes o
            JOIN title_merge t2 ON t2.kind = 'season' AND t2.drop_id = o.season_id
            WHERE t2.keep_id = t.keep_id AND o.number = e.number)) AS keep_id
    FROM title_merge t JOIN episodes e ON e.season_id = t.drop_id
    WHERE t.kind = 'season') x
WHERE x.keep_id <> x.drop_id;

-- The episodes and seasons that stay move under the kept rows.
UPDATE episodes SET season_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = 'season' AND t.drop_id = episodes.season_id)
    WHERE season_id IN (SELECT drop_id FROM title_merge WHERE kind = 'season')
    AND id NOT IN (SELECT drop_id FROM title_merge WHERE kind = 'episode');
UPDATE seasons SET series_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = 'series' AND t.drop_id = seasons.series_id)
    WHERE series_id IN (SELECT drop_id FROM title_merge WHERE kind = 'series')
    AND id NOT IN (SELECT drop_id FROM title_merge WHERE kind = 'season');
UPDATE episodes SET series_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = 'series' AND t.drop_id = episodes.series_id)
    WHERE series_id IN (SELECT drop_id FROM title_merge WHERE kind = 'series')
    AND id NOT IN (SELECT drop_id FROM title_merge WHERE kind = 'episode');

-- Monitoring and the quality profile.
UPDATE movies SET monitored = TRUE WHERE NOT monitored AND id IN (
    SELECT t.keep_id FROM title_merge t JOIN movies d ON d.id = t.drop_id
    WHERE t.kind = 'movie' AND d.monitored);
UPDATE series SET monitored = TRUE WHERE NOT monitored AND id IN (
    SELECT t.keep_id FROM title_merge t JOIN series d ON d.id = t.drop_id
    WHERE t.kind = 'series' AND d.monitored);
UPDATE seasons SET monitored = TRUE WHERE NOT monitored AND id IN (
    SELECT t.keep_id FROM title_merge t JOIN seasons d ON d.id = t.drop_id
    WHERE t.kind = 'season' AND d.monitored);
UPDATE episodes SET monitored = TRUE WHERE NOT monitored AND id IN (
    SELECT t.keep_id FROM title_merge t JOIN episodes d ON d.id = t.drop_id
    WHERE t.kind = 'episode' AND d.monitored);
UPDATE movies SET profile_id = (SELECT d.profile_id FROM title_merge t
        JOIN movies d ON d.id = t.drop_id
        WHERE t.kind = 'movie' AND t.keep_id = movies.id AND d.profile_id IS NOT NULL
        ORDER BY d.added_at DESC, d.id DESC LIMIT 1)
    WHERE profile_id IS NULL AND id IN (SELECT keep_id FROM title_merge WHERE kind = 'movie');
UPDATE series SET profile_id = (SELECT d.profile_id FROM title_merge t
        JOIN series d ON d.id = t.drop_id
        WHERE t.kind = 'series' AND t.keep_id = series.id AND d.profile_id IS NOT NULL
        ORDER BY d.added_at DESC, d.id DESC LIMIT 1)
    WHERE profile_id IS NULL AND id IN (SELECT keep_id FROM title_merge WHERE kind = 'series');

-- Files and images move.
UPDATE video_files SET owner_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = video_files.owner_kind AND t.drop_id = video_files.owner_id)
    WHERE EXISTS (SELECT 1 FROM title_merge t
        WHERE t.kind = video_files.owner_kind AND t.drop_id = video_files.owner_id);
UPDATE images SET owner_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = images.owner_kind AND t.drop_id = images.owner_id)
    WHERE EXISTS (SELECT 1 FROM title_merge t
        WHERE t.kind = images.owner_kind AND t.drop_id = images.owner_id);
UPDATE episodes SET has_file = EXISTS (SELECT 1 FROM video_files f
        WHERE f.owner_kind = 'episode' AND f.owner_id = episodes.id AND f.removed_at IS NULL)
    WHERE id IN (SELECT keep_id FROM title_merge WHERE kind = 'episode');

-- Watch progress: every user with a moved row sees a new revision; then
-- the newest save of each user wins (a tie keeps the kept row's).
UPDATE progress_revisions SET revision = revision + 1 WHERE user_id IN (
    SELECT w.user_id FROM watch_progress w
    JOIN title_merge t ON t.kind = w.owner_kind AND t.drop_id = w.owner_id);
DELETE FROM watch_progress WHERE EXISTS (
    SELECT 1 FROM title_merge t JOIN watch_progress o
        ON o.user_id = watch_progress.user_id AND o.owner_kind = t.kind
    WHERE t.kind = watch_progress.owner_kind AND t.drop_id = watch_progress.owner_id
    AND ((o.owner_id = t.keep_id AND o.updated_at >= watch_progress.updated_at)
        OR EXISTS (SELECT 1 FROM title_merge t2
            WHERE t2.kind = t.kind AND t2.keep_id = t.keep_id AND t2.drop_id = o.owner_id
            AND t2.drop_id <> t.drop_id
            AND (o.updated_at > watch_progress.updated_at
                OR (o.updated_at = watch_progress.updated_at AND t2.drop_id < t.drop_id)))));
DELETE FROM watch_progress WHERE EXISTS (
    SELECT 1 FROM title_merge t JOIN watch_progress o
        ON o.user_id = watch_progress.user_id AND o.owner_kind = t.kind AND o.owner_id = t.drop_id
    WHERE t.kind = watch_progress.owner_kind AND t.keep_id = watch_progress.owner_id
    AND o.updated_at > watch_progress.updated_at);
UPDATE watch_progress SET owner_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = watch_progress.owner_kind AND t.drop_id = watch_progress.owner_id)
    WHERE EXISTS (SELECT 1 FROM title_merge t
        WHERE t.kind = watch_progress.owner_kind AND t.drop_id = watch_progress.owner_id);

-- Keyed rows: the kept row's wins, then the smallest dropped id's.
DELETE FROM external_ids WHERE EXISTS (
    SELECT 1 FROM title_merge t JOIN external_ids o
        ON o.owner_kind = t.kind AND o.provider = external_ids.provider
    WHERE t.kind = external_ids.owner_kind AND t.drop_id = external_ids.owner_id
    AND (o.owner_id = t.keep_id OR EXISTS (SELECT 1 FROM title_merge t2
        WHERE t2.kind = t.kind AND t2.keep_id = t.keep_id AND t2.drop_id = o.owner_id
        AND t2.drop_id < t.drop_id)));
UPDATE external_ids SET owner_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = external_ids.owner_kind AND t.drop_id = external_ids.owner_id)
    WHERE EXISTS (SELECT 1 FROM title_merge t
        WHERE t.kind = external_ids.owner_kind AND t.drop_id = external_ids.owner_id);
DELETE FROM credits WHERE EXISTS (
    SELECT 1 FROM title_merge t JOIN credits o
        ON o.owner_kind = t.kind AND o.provider = credits.provider
    WHERE t.kind = credits.owner_kind AND t.drop_id = credits.owner_id
    AND (o.owner_id = t.keep_id OR EXISTS (SELECT 1 FROM title_merge t2
        WHERE t2.kind = t.kind AND t2.keep_id = t.keep_id AND t2.drop_id = o.owner_id
        AND t2.drop_id < t.drop_id)));
UPDATE credits SET owner_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = credits.owner_kind AND t.drop_id = credits.owner_id)
    WHERE EXISTS (SELECT 1 FROM title_merge t
        WHERE t.kind = credits.owner_kind AND t.drop_id = credits.owner_id);
DELETE FROM title_tags WHERE EXISTS (
    SELECT 1 FROM title_merge t JOIN title_tags o
        ON o.title_kind = t.kind AND o.tag = title_tags.tag
    WHERE t.kind = title_tags.title_kind AND t.drop_id = title_tags.title_id
    AND (o.title_id = t.keep_id OR EXISTS (SELECT 1 FROM title_merge t2
        WHERE t2.kind = t.kind AND t2.keep_id = t.keep_id AND t2.drop_id = o.title_id
        AND t2.drop_id < t.drop_id)));
UPDATE title_tags SET title_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = title_tags.title_kind AND t.drop_id = title_tags.title_id)
    WHERE EXISTS (SELECT 1 FROM title_merge t
        WHERE t.kind = title_tags.title_kind AND t.drop_id = title_tags.title_id);
DELETE FROM segment_scope WHERE EXISTS (
    SELECT 1 FROM title_merge t JOIN segment_scope o ON o.owner_kind = t.kind
    WHERE t.kind = segment_scope.owner_kind AND t.drop_id = segment_scope.owner_id
    AND (o.owner_id = t.keep_id OR EXISTS (SELECT 1 FROM title_merge t2
        WHERE t2.kind = t.kind AND t2.keep_id = t.keep_id AND t2.drop_id = o.owner_id
        AND t2.drop_id < t.drop_id)));
UPDATE segment_scope SET owner_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = segment_scope.owner_kind AND t.drop_id = segment_scope.owner_id)
    WHERE EXISTS (SELECT 1 FROM title_merge t
        WHERE t.kind = segment_scope.owner_kind AND t.drop_id = segment_scope.owner_id);
DELETE FROM movie_provider_data WHERE EXISTS (
    SELECT 1 FROM title_merge t JOIN movie_provider_data o
        ON o.provider = movie_provider_data.provider
    WHERE t.kind = 'movie' AND t.drop_id = movie_provider_data.movie_id
    AND (o.movie_id = t.keep_id OR EXISTS (SELECT 1 FROM title_merge t2
        WHERE t2.kind = t.kind AND t2.keep_id = t.keep_id AND t2.drop_id = o.movie_id
        AND t2.drop_id < t.drop_id)));
UPDATE movie_provider_data SET movie_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = 'movie' AND t.drop_id = movie_provider_data.movie_id)
    WHERE movie_id IN (SELECT drop_id FROM title_merge WHERE kind = 'movie');
DELETE FROM series_provider_data WHERE EXISTS (
    SELECT 1 FROM title_merge t JOIN series_provider_data o
        ON o.provider = series_provider_data.provider
    WHERE t.kind = 'series' AND t.drop_id = series_provider_data.series_id
    AND (o.series_id = t.keep_id OR EXISTS (SELECT 1 FROM title_merge t2
        WHERE t2.kind = t.kind AND t2.keep_id = t.keep_id AND t2.drop_id = o.series_id
        AND t2.drop_id < t.drop_id)));
UPDATE series_provider_data SET series_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = 'series' AND t.drop_id = series_provider_data.series_id)
    WHERE series_id IN (SELECT drop_id FROM title_merge WHERE kind = 'series');

-- History, Lounge rooms and segment runs.
UPDATE title_history SET title_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = title_history.title_kind AND t.drop_id = title_history.title_id)
    WHERE EXISTS (SELECT 1 FROM title_merge t
        WHERE t.kind = title_history.title_kind AND t.drop_id = title_history.title_id);
UPDATE title_history SET episode_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind = 'episode' AND t.drop_id = title_history.episode_id)
    WHERE episode_id IN (SELECT drop_id FROM title_merge WHERE kind = 'episode');
UPDATE lounges SET item_id = (SELECT t.keep_id FROM title_merge t
        WHERE t.kind IN ('movie', 'episode') AND t.drop_id = lounges.item_id)
    WHERE item_id IN (SELECT drop_id FROM title_merge WHERE kind IN ('movie', 'episode'));
-- A merged season's episodes changed: its stored run no longer holds.
DELETE FROM segment_runs WHERE season_id IN (
    SELECT drop_id FROM title_merge WHERE kind = 'season'
    UNION SELECT keep_id FROM title_merge WHERE kind = 'season');

-- The dropped rows go.
DELETE FROM episodes WHERE id IN (SELECT drop_id FROM title_merge WHERE kind = 'episode');
DELETE FROM seasons WHERE id IN (SELECT drop_id FROM title_merge WHERE kind = 'season');
DELETE FROM series WHERE id IN (SELECT drop_id FROM title_merge WHERE kind = 'series');
DELETE FROM movies WHERE id IN (SELECT drop_id FROM title_merge WHERE kind = 'movie');
-- ---- end of the copy ----

DROP TABLE title_merge;

CREATE UNIQUE INDEX IF NOT EXISTS series_library_metadata ON series (library_id, metadata_id);
CREATE UNIQUE INDEX IF NOT EXISTS movies_library_metadata ON movies (library_id, metadata_id);
