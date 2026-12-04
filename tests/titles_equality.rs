//! O30 on the seeded catalog (plan 10.1): the series branch's "has a playable
//! episode file" EXISTS, Go's join-shaped text against the port's nested text,
//! over the 110k-title catalog `go-final:parity/gotools/seedcatalog` writes.
//!
//! Two runs, each gated because the catalog is large:
//!
//! - SQLite: `KOWNIP_TEST_PERF_DB=<path>/moss.db`, the file
//!   `go-final:parity/gotools/seedcatalog` wrote for the 9.5 performance check. It is
//!   copied to a temporary directory first, so the original is never written.
//! - Postgres: `KOWNIP_TEST_PERF_PG=1` together with `KOWNIP_TEST_POSTGRES_DSN`.
//!   The catalog is generated in the run's own schema with `generate_series`
//!   (the same shape: 10k movies, 2k series of 50 episodes, every file probed),
//!   so the routine Postgres suite stays fast.
//!
//! Both add plan 10.1's edge rows by hand: a series whose only file is removed,
//! one whose only file is unprobed, one with no episodes, and one whose only
//! probed file is one episode of many. Every sort is compared with and without
//! a library filter, a genre, a tag, a search term and a cursor, and the rows
//! must be identical: the same count, every value of every row, in the same
//! order, and never an empty result (a scenario that returns nothing proves
//! nothing).

use std::path::Path;

use moss::catalog::{
    Store, TitleCursor, TitleFilter, TitleQuery, TitleScope, OWNER_EPISODE, OWNER_SERIES,
    TITLE_SERIES,
};
use moss::platform::db::{self, Value};

const PERF_DB_ENV: &str = "KOWNIP_TEST_PERF_DB";
const PERF_PG_ENV: &str = "KOWNIP_TEST_PERF_PG";

/// Go's pre-O30 playable rule, from `internal/catalog/titles_list.go:279-289`.
const GO_HAS_PROBED_FILE: &str = "EXISTS (SELECT 1 FROM episodes e JOIN video_files f ON f.owner_id = e.id WHERE e.series_id = series.id AND f.owner_kind = ? AND f.removed_at IS NULL AND f.probed_at IS NOT NULL)";
/// Go's pre-O30 live-file rule, from the same query's `WHERE`.
const GO_HAS_FILE: &str = "EXISTS (SELECT 1 FROM episodes e JOIN video_files f ON f.owner_id = e.id WHERE e.series_id = series.id AND f.owner_kind = ? AND f.removed_at IS NULL)";
/// The nested playable rule production must write.
const NESTED_HAS_PROBED_FILE: &str = "EXISTS (SELECT 1 FROM episodes e WHERE e.series_id = series.id AND EXISTS (SELECT 1 FROM video_files f WHERE f.owner_kind = ? AND f.owner_id = e.id AND f.removed_at IS NULL AND f.probed_at IS NOT NULL))";
/// The nested live-file rule production must write.
const NESTED_HAS_FILE: &str = "EXISTS (SELECT 1 FROM episodes e WHERE e.series_id = series.id AND EXISTS (SELECT 1 FROM video_files f WHERE f.owner_kind = ? AND f.owner_id = e.id AND f.removed_at IS NULL))";

/// The sorts a title list accepts.
const SORTS: [&str; 6] = [
    "added_desc",
    "release_desc",
    "rating_desc",
    "episode_added_desc",
    "episode_aired_desc",
    "title",
];

/// Rewrites O30's nested text back to Go's join-shaped text, requiring that the
/// production query still holds the nested form.
fn go_text(sql: &str) -> String {
    let mut out = sql.to_string();
    for (nested, joined) in [
        (NESTED_HAS_PROBED_FILE, GO_HAS_PROBED_FILE),
        (NESTED_HAS_FILE, GO_HAS_FILE),
    ] {
        let before = out.clone();
        out = out.replace(nested, joined);
        assert_ne!(out, before, "the query no longer holds {nested:?}: {sql}");
    }
    assert!(
        !out.contains("AND EXISTS (SELECT 1 FROM video_files f"),
        "the query still holds a nested video_files EXISTS: {sql}"
    );
    out
}

fn bind_all(mut query: db::Query, args: &[Value]) -> db::Query {
    for arg in args {
        query = query.bind(arg.clone());
    }
    query
}

/// One row's values as text, in column order. Both queries select the same
/// columns of the same expressions, so the conversions are the same on both
/// sides and a differing value is a differing row.
fn row_values(row: &db::Row) -> Vec<String> {
    row.columns()
        .iter()
        .enumerate()
        .map(|(index, _)| {
            row.get_index::<Option<String>>(index)
                .map(|value| value.unwrap_or_else(|| "<null>".to_string()))
                .or_else(|_| row.get_index::<i64>(index).map(|value| value.to_string()))
                .or_else(|_| {
                    row.get_index::<f64>(index)
                        .map(|value| format!("{value:?}"))
                })
                .or_else(|_| row.get_index::<bool>(index).map(|value| value.to_string()))
                .unwrap_or_else(|error| format!("<{error}>"))
        })
        .collect()
}

async fn rows_of(db: &db::Db, sql: &str, args: &[Value]) -> Vec<db::Row> {
    bind_all(db.query(sql), args)
        .fetch_all(db)
        .await
        .unwrap_or_else(|e| panic!("query: {e}"))
}

/// One `COUNT(*) AS n` answer.
async fn scalar(db: &db::Db, sql: &str, args: &[Value]) -> i64 {
    let row = bind_all(db.query(sql), args)
        .fetch_one(db)
        .await
        .unwrap_or_else(|e| panic!("scalar {sql}: {e}"));
    row.get("n").unwrap_or_else(|e| panic!("scalar {sql}: {e}"))
}

/// Runs `new_sql` and `old_sql` (the same query, the two EXISTS shapes) and
/// requires the same rows: every value of every row, in the same order. Returns
/// the row count.
async fn assert_same_rows(
    db: &db::Db,
    new_sql: &str,
    old_sql: &str,
    args: &[Value],
    label: &str,
) -> usize {
    let new_rows = rows_of(db, new_sql, args).await;
    let old_rows = rows_of(db, old_sql, args).await;
    assert_eq!(new_rows.len(), old_rows.len(), "{label}: row count");
    for (position, (new_row, old_row)) in new_rows.iter().zip(old_rows.iter()).enumerate() {
        let (new_values, old_values) = (row_values(new_row), row_values(old_row));
        assert_eq!(new_values, old_values, "{label}: row {position}");
    }
    new_rows.len()
}

/// The sort key of `sort`, read from a result row as the text a cursor carries.
fn cursor_key(sort: &str, row: &db::Row) -> String {
    match sort {
        // SQLite hands a COALESCE of an integer and a real back as either; the
        // cursor only has to parse, so a missing value is the sort's default.
        "added_desc" | "episode_added_desc" => row.get::<i64>("sort_key").unwrap_or(0).to_string(),
        "rating_desc" => format!("{}", row.get::<f64>("sort_key").unwrap_or(-1.0)),
        _ => row.get::<String>("sort_key").expect("sort_key"),
    }
}

/// Inserts `series` with a season `episodes` long, one file per episode, the
/// files at the 1-based `probed` numbers probed and the file of `removed`
/// soft-deleted. Returns nothing: the caller knows the ids it passed.
#[allow(clippy::too_many_arguments)]
async fn insert_series(
    db: &db::Db,
    library_id: &str,
    id: &str,
    title: &str,
    year: i64,
    genres: &str,
    episodes: i64,
    probed: &[i64],
    removed: Option<i64>,
) {
    db.query(
        "INSERT INTO series (id, library_id, title, sort_title, year, match_status, overview, \
         added_at, updated_at, genres) VALUES (?, ?, ?, ?, ?, 'matched', 'edge', 1, 1, ?)",
    )
    .bind(id)
    .bind(library_id)
    .bind(title)
    .bind(title.to_lowercase())
    .bind(year)
    .bind(genres)
    .execute(db)
    .await
    .expect("edge series");
    let season = format!("{id}-season");
    db.query(
        "INSERT INTO seasons (id, series_id, number, added_at, updated_at) VALUES (?, ?, 1, 1, 1)",
    )
    .bind(&season)
    .bind(id)
    .execute(db)
    .await
    .expect("edge season");
    for number in 1..=episodes {
        let episode = format!("{id}-e{number}");
        db.query(
            "INSERT INTO episodes (id, season_id, series_id, number, title, overview, match_status, \
             added_at, updated_at) VALUES (?, ?, ?, ?, ?, 'edge', 'matched', 1, 1)",
        )
        .bind(&episode)
        .bind(&season)
        .bind(id)
        .bind(number)
        .bind(format!("Episode {number}"))
        .execute(db)
        .await
        .expect("edge episode");
        // An unprobed file has no probe time at all (NULL), which is what the
        // scan leaves behind; zero would be a probed file.
        let probed_at: Option<i64> = if probed.contains(&number) {
            Some(1)
        } else {
            None
        };
        let removed_at: Option<i64> = if removed == Some(number) {
            Some(1)
        } else {
            None
        };
        db.query(
            "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, \
             version, probed_at, removed_at, added_at) VALUES (?, ?, ?, ?, ?, 1, 1, 'v1', ?, ?, 1)",
        )
        .bind(format!("{id}-f{number}"))
        .bind(OWNER_EPISODE)
        .bind(&episode)
        .bind(library_id)
        .bind(format!("{id}/{number}.mkv"))
        .bind(probed_at)
        .bind(removed_at)
        .execute(db)
        .await
        .expect("edge file");
    }
}

/// Plan 10.1's edge rows, the five subjects of the genre and the tag, and the
/// library they live in.
struct Edge {
    library: String,
    gone: String,
    unprobed: String,
    empty: String,
    one_of_many: String,
    total_series: i64,
    search: &'static str,
}

/// Adds the edge rows and the filter subjects to the seeded catalog. `dump` is
/// the SQL under test: whatever it reports as present is the expectation, so
/// the caller can require every scenario to be non-empty.
async fn add_edges(db: &db::Db, shows_library: &str, search: &'static str) -> Edge {
    let edge_library = "edge-shows";
    db.query(
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, 'Edge', 'shows', '/edge', 2)",
    )
    .bind(edge_library)
    .execute(db)
    .await
    .expect("edge library");

    insert_series(
        db,
        edge_library,
        "edge-gone",
        "Edge Gone",
        2000,
        "[]",
        1,
        &[1],
        Some(1),
    )
    .await;
    insert_series(
        db,
        edge_library,
        "edge-unprobed",
        "Edge Unprobed",
        2000,
        "[]",
        1,
        &[],
        None,
    )
    .await;
    insert_series(
        db,
        edge_library,
        "edge-empty",
        "Edge Empty",
        2000,
        "[]",
        0,
        &[],
        None,
    )
    .await;
    insert_series(
        db,
        edge_library,
        "edge-one-of-many",
        "Edge One Of Many",
        2000,
        "[]",
        50,
        &[7],
        None,
    )
    .await;
    insert_series(
        db,
        edge_library,
        "edge-probed",
        "Edge Probed",
        2000,
        "[]",
        3,
        &[1, 2, 3],
        None,
    )
    .await;

    // A genre and a tag to filter on. Both go on eight series of the shows
    // library, so every filter has rows to keep and rows to drop.
    let genre_ids: Vec<String> = db
        .query("SELECT id FROM series WHERE library_id = ? ORDER BY sort_title LIMIT 8")
        .bind(shows_library)
        .fetch_all(db)
        .await
        .expect("genre rows")
        .iter()
        .map(|row| row.get::<String>("id").expect("id"))
        .collect();
    for id in &genre_ids {
        db.query("UPDATE series SET genres = ? WHERE id = ?")
            .bind(r#"["Sitcom"]"#)
            .bind(id)
            .execute(db)
            .await
            .expect("genre");
    }
    let tag_ids: Vec<String> = db
        .query("SELECT id FROM series WHERE library_id = ? ORDER BY sort_title DESC LIMIT 8")
        .bind(shows_library)
        .fetch_all(db)
        .await
        .expect("tag rows")
        .iter()
        .map(|row| row.get::<String>("id").expect("id"))
        .collect();
    for id in &tag_ids {
        db.query(
            "INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES (?, ?, 'favourite', 1)",
        )
        .bind(OWNER_SERIES)
        .bind(id)
        .execute(db)
        .await
        .expect("tag");
    }

    let total_series = scalar(db, "SELECT COUNT(*) AS n FROM series", &[]).await;
    Edge {
        library: edge_library.to_string(),
        gone: "edge-gone".to_string(),
        unprobed: "edge-unprobed".to_string(),
        empty: "edge-empty".to_string(),
        one_of_many: "edge-one-of-many".to_string(),
        total_series,
        search,
    }
}

/// Plan 10.1's edge rows: exactly the live series are listed, `playable` comes
/// from a probed file, and Go's text agrees.
async fn check_edges(db: &db::Db, store: &Store, edge: &Edge) {
    let (new_sql, args) = store
        .title_branch_sql_for_test(
            &TitleQuery {
                scope: TitleScope {
                    all: true,
                    ..TitleScope::default()
                },
                filter: TitleFilter {
                    kind: TITLE_SERIES.to_string(),
                    library_ids: vec![edge.library.clone()],
                    ..TitleFilter::default()
                },
                sort: "title".to_string(),
                limit: 100,
                ..TitleQuery::default()
            },
            TITLE_SERIES,
            &edge.library,
        )
        .expect("sql");
    let old_sql = go_text(&new_sql);
    assert_same_rows(db, &new_sql, &old_sql, &args, "edge rows").await;
    let rows = rows_of(db, &new_sql, &args).await;
    let got: Vec<(String, bool)> = rows
        .iter()
        .map(|row| {
            (
                row.get::<String>("id").expect("id"),
                row.get::<bool>("playable").expect("playable"),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (edge.one_of_many.clone(), true),
            ("edge-probed".to_string(), true),
            (edge.unprobed.clone(), false),
        ],
        "edge rows: exactly the live series, playable from a probed file"
    );
    for excluded in [&edge.gone, &edge.empty] {
        assert!(
            !got.iter().any(|(id, _)| id == excluded),
            "{excluded:?} is listed"
        );
    }
}

/// Runs the whole matrix: every sort bare, with a library filter, a genre, a
/// tag, a search term and a cursor.
async fn check_matrix(db: &db::Db, store: &Store, shows_library: &str, edge: &Edge) {
    // The cheap check first: a mistake there should not cost the full matrix.
    check_edges(db, store, edge).await;

    for sort in SORTS {
        let scenarios: Vec<(&str, TitleQuery)> = vec![
            ("bare", TitleQuery::default()),
            ("library", TitleQuery::default()),
            (
                "genre",
                TitleQuery {
                    filter: TitleFilter {
                        genre: "Sitcom".to_string(),
                        ..TitleFilter::default()
                    },
                    ..TitleQuery::default()
                },
            ),
            (
                "tag",
                TitleQuery {
                    filter: TitleFilter {
                        tag: "favourite".to_string(),
                        ..TitleFilter::default()
                    },
                    ..TitleQuery::default()
                },
            ),
            (
                "search",
                TitleQuery {
                    search: edge.search.to_string(),
                    ..TitleQuery::default()
                },
            ),
            ("cursor", TitleQuery::default()),
        ];
        for (name, scenario) in scenarios {
            // A search needs one library, as the endpoint does; the library
            // filter case scopes the same way.
            let library = if name == "library" || name == "search" {
                shows_library
            } else {
                ""
            };
            let mut query = scenario.clone();
            query.sort = sort.to_string();
            query.limit = 50;
            query.scope = TitleScope {
                all: true,
                libraries: Vec::new(),
            };
            if name == "cursor" {
                // A position 20 rows into the same page, read from the new
                // query, so the cursor is a real split for this sort.
                let (sql, args) = store
                    .title_branch_sql_for_test(&query, TITLE_SERIES, library)
                    .expect("sql");
                let rows = bind_all(db.query(&sql), &args)
                    .fetch_all(db)
                    .await
                    .expect("cursor rows");
                let row = rows.get(20).unwrap_or_else(|| {
                    panic!("{sort} {name}: fewer than 21 rows to put a cursor at")
                });
                query.after = Some(TitleCursor {
                    sort: sort.to_string(),
                    key: cursor_key(sort, row),
                    id: row.get::<String>("id").expect("id"),
                });
            }
            let label = format!("{sort}/{name}");
            let (new_sql, args) = store
                .title_branch_sql_for_test(&query, TITLE_SERIES, library)
                .expect("sql");
            let old_sql = go_text(&new_sql);
            let rows = assert_same_rows(db, &new_sql, &old_sql, &args, &label).await;
            assert!(
                rows > 0,
                "{label}: no rows, so the comparison proves nothing"
            );
        }
    }

    // The catalog is the one the plan measures: at least 2k series with files.
    assert!(
        edge.total_series >= 2000,
        "the seeded catalog changed shape ({} series)",
        edge.total_series
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn titles_equality_on_the_seeded_sqlite_catalog() {
    let source = match std::env::var(PERF_DB_ENV) {
        Ok(value) if !value.is_empty() => std::path::PathBuf::from(value),
        _ => {
            eprintln!(
                "{PERF_DB_ENV} is not set: skipping the seeded-catalog titles comparison on SQLite"
            );
            return;
        }
    };
    assert!(
        Path::new(&source).is_file(),
        "{}: not a file",
        source.display()
    );

    let work = tempfile::tempdir().expect("temp dir");
    let db_path = work.path().join("moss.db");
    std::fs::copy(&source, &db_path).expect("copy the seeded catalog");
    let dsn = db_path.to_string_lossy().into_owned();
    let database = db::open_sqlite(&dsn).await.expect("open database");
    let store = Store::new(database.clone());

    // `seedcatalog` seeds `Films` and `Shows` as ids 1 and 2.
    let shows = "00000000-0000-4000-8000-000000000002";
    let edge = add_edges(&database, shows, "night").await;
    check_matrix(&database, &store, shows, &edge).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn titles_equality_on_the_seeded_postgres_catalog() {
    if std::env::var(PERF_PG_ENV).is_err() {
        eprintln!(
            "{PERF_PG_ENV} is not set: skipping the seeded-catalog titles comparison on Postgres"
        );
        return;
    }
    if std::env::var(db::dbtest::ENV_POSTGRES_DSN)
        .unwrap_or_default()
        .is_empty()
    {
        eprintln!(
            "{} is not set: skipping the seeded-catalog titles comparison on Postgres",
            db::dbtest::ENV_POSTGRES_DSN
        );
        return;
    }
    let test = db::dbtest::open_test_db().await;
    let database = test.db();

    // The seedcatalog shape: 10k movies, 2k series of 50 episodes, every file
    // probed. Generated in SQL so the run stays quick.
    database
        .query(
            "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES \
             ('seed-films', 'Films', 'movies', '/m', 1), ('seed-shows', 'Shows', 'shows', '/s', 1)",
        )
        .execute(database)
        .await
        .expect("libraries");
    database
        .query(
            "INSERT INTO movies (id, library_id, title, sort_title, year, match_status, overview, \
             added_at, updated_at) \
             SELECT 'seed-movie-' || g, 'seed-films', 'Movie ' || g, 'movie ' || g, \
                    1950 + (g % 75), 'matched', 'overview', 1, 1 \
             FROM generate_series(1, 10000) AS g",
        )
        .execute(database)
        .await
        .expect("movies");
    database
        .query(
            "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, \
             version, probed_at, added_at) \
             SELECT 'seed-mfile-' || g, 'movie', 'seed-movie-' || g, 'seed-films', \
                    'm' || g || '.mkv', 1, 1, 'v1', 1, 1 \
             FROM generate_series(1, 10000) AS g",
        )
        .execute(database)
        .await
        .expect("movie files");
    database
        .query(
            "INSERT INTO series (id, library_id, title, sort_title, year, match_status, overview, \
             added_at, updated_at) \
             SELECT 'seed-series-' || g, 'seed-shows', 'Show ' || g, 'show ' || g, \
                    1960 + (g % 65), 'matched', 'overview', 1, 1 \
             FROM generate_series(1, 2000) AS g",
        )
        .execute(database)
        .await
        .expect("series");
    database
        .query(
            "INSERT INTO seasons (id, series_id, number, added_at, updated_at) \
             SELECT 'seed-season-' || g, 'seed-series-' || g, 1, 1, 1 \
             FROM generate_series(1, 2000) AS g",
        )
        .execute(database)
        .await
        .expect("seasons");
    database
        .query(
            "INSERT INTO episodes (id, season_id, series_id, number, title, overview, \
             match_status, added_at, updated_at) \
             SELECT 'seed-ep-' || g || '-' || n, 'seed-season-' || g, 'seed-series-' || g, n, \
                    'Episode ' || n, 'overview', 'matched', 1, 1 \
             FROM generate_series(1, 2000) AS g, generate_series(1, 50) AS n",
        )
        .execute(database)
        .await
        .expect("episodes");
    database
        .query(
            "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, \
             mtime_ms, version, probed_at, added_at) \
             SELECT 'seed-efile-' || g || '-' || n, 'episode', 'seed-ep-' || g || '-' || n, \
                    'seed-shows', 's' || g || '/' || n || '.mkv', 1, 1, 'v1', 1, 1 \
             FROM generate_series(1, 2000) AS g, generate_series(1, 50) AS n",
        )
        .execute(database)
        .await
        .expect("episode files");

    let store = Store::new(database.clone());
    let edge = add_edges(database, "seed-shows", "show").await;
    check_matrix(database, &store, "seed-shows", &edge).await;
}
