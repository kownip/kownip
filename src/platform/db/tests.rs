//! Ports of `internal/platform/db/db_test.go` and `rebind_test.go`, plus the
//! evidence tests for the `sqlx::Any` decision (handoff O2).

use super::dbtest;
use super::migrate::{apply_migration, create_migrations_table};
use super::{open, Db, MIGRATIONS};
use crate::platform::config::Config;

async fn exec(db: &Db, query: &str) -> Result<(), super::Error> {
    db.execute(query).await.map(|_| ())
}

async fn scalar_i64(db: &Db, query: &str) -> i64 {
    db.fetch_one(query)
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"))
        .get_index::<i64>(0)
        .unwrap_or_else(|e| panic!("{query}: {e}"))
}

async fn count(db: &Db, table: &str) -> i64 {
    scalar_i64(db, &format!("SELECT COUNT(*) FROM {table}")).await
}

async fn assert_applied(db: &Db) {
    let n = scalar_i64(db, "SELECT COUNT(*) FROM schema_migrations").await;
    assert_eq!(n as usize, MIGRATIONS.len());
    for (version, _) in MIGRATIONS {
        let found = db
            .query("SELECT COUNT(*) FROM schema_migrations WHERE version = ?")
            .bind(*version)
            .fetch_one(db)
            .await
            .unwrap()
            .get_index::<i64>(0)
            .unwrap();
        assert_eq!(found, 1, "migration {version:?} recorded {found} times");
    }
}

#[tokio::test]
async fn migrates_sqlite() {
    let dir = tempfile::TempDir::new().unwrap();
    let file = dir.path().join("moss.db");
    let cases: Vec<(&str, String)> = vec![
        ("temp file", file.to_string_lossy().into_owned()),
        ("in memory", ":memory:".to_string()),
    ];
    assert!(!MIGRATIONS.is_empty(), "no embedded migrations");
    for (name, dsn) in cases {
        let db = open(&Config {
            db_driver: "sqlite".to_string(),
            db_dsn: dsn,
            ..Config::default()
        })
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        db.migrate()
            .await
            .unwrap_or_else(|e| panic!("{name}: first migrate {e}"));
        assert_applied(&db).await;
        db.migrate()
            .await
            .unwrap_or_else(|e| panic!("{name}: second migrate {e}"));
        assert_applied(&db).await;
        db.close().await;
    }
}

#[tokio::test]
async fn logo_migration_preserves_images() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();

    // Bring the database up to just before the logo migration.
    create_migrations_table(&db).await.unwrap();
    for (version, body) in MIGRATIONS {
        if *version == "0017_logo_images" {
            break;
        }
        apply_migration(&db, version, body).await.unwrap();
    }
    exec(
        &db,
        "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at) VALUES ('old', 'movie', 'm1', 'backdrop', 'old.jpg', 1)",
    )
    .await
    .unwrap();

    db.migrate().await.unwrap();
    exec(
        &db,
        "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at) VALUES ('new', 'movie', 'm1', 'logo', 'logo.png', 2)",
    )
    .await
    .unwrap();
    let n = scalar_i64(
        &db,
        "SELECT COUNT(*) FROM images WHERE id IN ('old', 'new')",
    )
    .await;
    assert_eq!(n, 2, "images after migration");
}

#[tokio::test]
async fn person_photos_migration_keeps_rows() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();

    create_migrations_table(&db).await.unwrap();
    for (version, body) in MIGRATIONS {
        if *version == "0065_person_photos" {
            break;
        }
        apply_migration(&db, version, body).await.unwrap();
    }
    for query in [
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lib1', 'Movies', 'movies', '/m', 1)",
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lib2', 'Shows', 'shows', '/s', 1)",
        "INSERT INTO credits_backfill_pending (library_id) VALUES ('lib2')",
        "INSERT INTO people (id, provider, provider_id, name, original_name, gender, known_for_department, popularity, profile_path) \
         VALUES ('p1', 'tmdb', '7', 'A', 'A', 0, 'Acting', 1.0, '/abc.jpg')",
        "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, source_url, created_at, last_viewed_at, size_bytes) \
         VALUES ('img', 'episode', 'e1', 'still', 'images/e1/still.jpg', 'https://x/s.jpg', 5, 6, 7)",
    ] {
        exec(&db, query).await.unwrap_or_else(|e| panic!("{query}: {e}"));
    }

    db.migrate().await.unwrap();

    let people = db
        .fetch_one("SELECT profile_url FROM people WHERE id = 'p1'")
        .await
        .unwrap();
    assert_eq!(people.get_index::<String>(0).unwrap(), "/abc.jpg");
    let image = db
        .fetch_one(
            "SELECT owner_kind, kind, file_path, source_url, created_at, last_viewed_at, size_bytes \
             FROM images WHERE id = 'img'",
        )
        .await
        .unwrap();
    assert_eq!(image.get_index::<String>(0).unwrap(), "episode");
    assert_eq!(image.get_index::<String>(1).unwrap(), "still");
    assert_eq!(image.get_index::<String>(2).unwrap(), "images/e1/still.jpg");
    assert_eq!(image.get_index::<String>(3).unwrap(), "https://x/s.jpg");
    assert_eq!(image.get_index::<i64>(4).unwrap(), 5);
    assert_eq!(image.get_index::<i64>(5).unwrap(), 6);
    assert_eq!(image.get_index::<i64>(6).unwrap(), 7);
    assert!(
        exec(&db, "SELECT 1 FROM credits_backfill_pending")
            .await
            .is_err(),
        "the credits backfill queue is dropped (0068)"
    );
    exec(
        &db,
        "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at) \
         VALUES ('photo', 'person', 'p1', 'profile', 'images/p1/profile.jpg', 8)",
    )
    .await
    .expect("a person's profile photo is allowed");
    assert!(
        exec(
            &db,
            "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at) \
             VALUES ('bad', 'person', 'p1', 'portrait', 'x.jpg', 8)",
        )
        .await
        .is_err(),
        "the kind check stays"
    );
    let indexes = scalar_i64(
        &db,
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'images_owner'",
    )
    .await;
    assert_eq!(indexes, 1, "the owner index is back");
}

#[tokio::test]
async fn fast_start_result_migration_clears_old_shapes_only() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();

    create_migrations_table(&db).await.unwrap();
    for (version, body) in MIGRATIONS {
        if *version == "0067_fast_start_result_shape" {
            break;
        }
        apply_migration(&db, version, body).await.unwrap();
    }
    for query in [
        "INSERT INTO jobs (id, kind, key, priority, state, result, created_at) \
         VALUES ('j1', 'fast-start', 'fast-start', 1, 'completed', '\"full\"', 1)",
        "INSERT INTO jobs (id, kind, key, priority, state, result, created_at) \
         VALUES ('j2', 'fast-start', 'fast-start', 1, 'completed', '{\"filled\":{\"bytes\":5}}', 2)",
        "INSERT INTO jobs (id, kind, key, priority, state, result, created_at) \
         VALUES ('j3', 'usenet-health', 'usenet-health', 1, 'completed', '{\"checked\":1}', 3)",
    ] {
        exec(&db, query).await.unwrap_or_else(|e| panic!("{query}: {e}"));
    }

    db.migrate().await.unwrap();

    assert_eq!(
        scalar_i64(
            &db,
            "SELECT COUNT(*) FROM jobs WHERE kind = 'fast-start' AND result IS NULL"
        )
        .await,
        2,
        "old fast-start results are cleared"
    );
    let kept = db
        .fetch_one("SELECT result FROM jobs WHERE id = 'j3'")
        .await
        .unwrap();
    assert_eq!(kept.get_index::<String>(0).unwrap(), r#"{"checked":1}"#);
    assert_eq!(count(&db, "jobs").await, 3, "the jobs stay");
}

#[tokio::test]
async fn catalog_schema_sqlite() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();
    db.migrate().await.unwrap();

    async fn must_exec(db: &Db, query: &str) {
        exec(db, query)
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"));
    }

    must_exec(&db, "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lib', 'Films', 'movies', '/m', 1)").await;
    must_exec(&db, "INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) VALUES ('mov', 'lib', 'Dune', 'dune', 1, 1)").await;
    must_exec(&db, "INSERT INTO movie_provider_data (movie_id, provider, fetched_at, payload) VALUES ('mov', 'tmdb', 1, '{}')").await;
    must_exec(&db, "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('movie', 'mov', 'tmdb', '438631')").await;
    must_exec(&db, "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('movie', 'mov', 'imdb', 'tt1160419')").await;
    must_exec(&db, "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) VALUES ('vf', 'movie', 'mov', 'lib', 'Dune.mkv', 1, 1, 'v1', 1)").await;
    must_exec(
        &db,
        "INSERT INTO tracks (id, video_file_id, type, number) VALUES ('t1', 'vf', 'audio', 1)",
    )
    .await;

    let rejected: &[(&str, &str)] = &[
        ("movie in unknown library", "INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) VALUES ('x', 'nope', 'A', 'a', 1, 1)"),
        ("track on unknown file", "INSERT INTO tracks (id, video_file_id, type, number) VALUES ('x', 'nope', 'audio', 1)"),
        ("duplicate track number", "INSERT INTO tracks (id, video_file_id, type, number) VALUES ('t2', 'vf', 'audio', 1)"),
        ("bad track type", "INSERT INTO tracks (id, video_file_id, type, number) VALUES ('t3', 'vf', 'data', 1)"),
        ("duplicate path in library", "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) VALUES ('vf2', 'movie', 'mov', 'lib', 'Dune.mkv', 1, 1, 'v1', 1)"),
        ("bad library kind", "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('l2', 'X', 'music', '/x', 1)"),
        ("second id from one provider", "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('movie', 'mov', 'tmdb', '1')"),
        ("bad external id owner kind", "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('album', 'mov', 'tmdb', '1')"),
        ("bad match status", "UPDATE movies SET match_status = 'maybe' WHERE id = 'mov'"),
    ];
    for (name, query) in rejected {
        assert!(
            exec(&db, query).await.is_err(),
            "{name}: statement was accepted"
        );
    }

    // Deleting a video file cascades to its tracks; deleting the movie cascades
    // to provider data; deleting the library cascades to everything under it.
    exec(&db, "DELETE FROM video_files WHERE id = 'vf'")
        .await
        .unwrap();
    assert_eq!(count(&db, "tracks").await, 0, "tracks after file delete");
    exec(&db, "DELETE FROM movies WHERE id = 'mov'")
        .await
        .unwrap();
    assert_eq!(
        count(&db, "movie_provider_data").await,
        0,
        "provider data after movie delete"
    );
    exec(&db, "INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) VALUES ('m2', 'lib', 'Arrival', 'arrival', 1, 1)").await.unwrap();
    exec(&db, "DELETE FROM libraries WHERE id = 'lib'")
        .await
        .unwrap();
    assert_eq!(count(&db, "movies").await, 0, "movies after library delete");
}

async fn open_file_db() -> (tempfile::TempDir, Db) {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: dir.path().join("moss.db").to_string_lossy().into_owned(),
        ..Config::default()
    })
    .await
    .unwrap();
    db.migrate().await.unwrap();
    (dir, db)
}

const INSERT_LIBRARY: &str =
    "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, 'n', 'movies', '/r', 1)";

#[tokio::test]
async fn sqlite_file_database_settings_apply_to_every_connection() {
    use sqlx::Row as _;

    let (_dir, db) = open_file_db().await;
    let pool = db.sqlite_pool().expect("sqlite");

    // Hold several connections at once so the pool has to open more than one.
    let mut connections = Vec::new();
    for _ in 0..3 {
        connections.push(pool.acquire().await.unwrap());
    }
    for (i, conn) in connections.iter_mut().enumerate() {
        let journal: String = sqlx::query("PRAGMA journal_mode")
            .fetch_one(&mut **conn)
            .await
            .unwrap()
            .get(0);
        assert_eq!(journal, "wal", "connection {i}: PRAGMA journal_mode");
        for (pragma, want) in [("foreign_keys", 1i64), ("busy_timeout", 5000)] {
            let got: i64 = sqlx::query(sqlx::AssertSqlSafe(format!("PRAGMA {pragma}")))
                .fetch_one(&mut **conn)
                .await
                .unwrap()
                .get(0);
            assert_eq!(got, want, "connection {i}: PRAGMA {pragma}");
        }
    }
}

#[tokio::test]
async fn sqlite_writer_commits_while_reader_is_mid_read() {
    use futures_util::TryStreamExt as _;

    let (_dir, db) = open_file_db().await;
    let pool = db.sqlite_pool().expect("sqlite");
    for id in ["a", "b", "c"] {
        db.query(INSERT_LIBRARY)
            .bind(id)
            .execute(&db)
            .await
            .unwrap();
    }

    // A reader that has fetched one row and not finished holds a read lock. In
    // SQLite's default journal mode a writer cannot commit until it is done; in
    // WAL mode it can.
    let mut reader = pool.acquire().await.unwrap();
    let mut rows = sqlx::query("SELECT id FROM libraries ORDER BY id").fetch(&mut *reader);
    assert!(rows.try_next().await.unwrap().is_some(), "no rows to read");

    let writer_db = db.clone();
    let written = tokio::spawn(async move {
        writer_db
            .query(INSERT_LIBRARY)
            .bind("d")
            .execute(&writer_db)
            .await
    });
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), written).await;
    let result = result.expect("a write blocked behind a reader");
    result
        .unwrap()
        .unwrap_or_else(|e| panic!("write while a reader is mid-read: {e}"));

    // The reader's view is unaffected by the new row.
    let mut n = 1;
    while rows.try_next().await.unwrap().is_some() {
        n += 1;
    }
    assert_eq!(n, 3, "reader saw its snapshot of 3 rows");
}

#[tokio::test]
async fn sqlite_concurrent_writers_wait() {
    let (_dir, db) = open_file_db().await;

    const WRITERS: usize = 16;
    let mut tasks = Vec::new();
    for i in 0..WRITERS {
        let plain = db.clone();
        tasks.push(tokio::spawn(async move {
            plain
                .query(INSERT_LIBRARY)
                .bind(format!("plain-{i}"))
                .execute(&plain)
                .await
                .map(|_| ())
        }));

        let transactional = db.clone();
        tasks.push(tokio::spawn(async move {
            let mut tx = transactional.begin().await?;
            let count = tx.query("SELECT COUNT(*) FROM libraries");
            tx.fetch_one(count).await?;
            let insert = tx.query(INSERT_LIBRARY).bind(format!("tx-{i}"));
            tx.execute(insert).await?;
            tx.commit().await
        }));
    }
    for task in tasks {
        task.await
            .unwrap()
            .unwrap_or_else(|e| panic!("concurrent write failed: {e}"));
    }
    assert_eq!(count(&db, "libraries").await, (WRITERS * 2) as i64);
}

#[tokio::test]
async fn sqlite_memory_database_uses_one_connection() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();
    let pool = db.sqlite_pool().expect("sqlite");
    assert_eq!(pool.options().get_max_connections(), 1);
}

#[tokio::test]
async fn open_rejects_unknown_driver() {
    assert!(open(&Config {
        db_driver: "mysql".to_string(),
        db_dsn: "dsn".to_string(),
        ..Config::default()
    })
    .await
    .is_err());
    assert!(open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: String::new(),
        ..Config::default()
    })
    .await
    .is_err());
}

#[tokio::test]
async fn migrates_postgres() {
    let dsn = std::env::var(dbtest::ENV_POSTGRES_DSN).unwrap_or_default();
    if dsn.is_empty() {
        eprintln!("KOWNIP_TEST_POSTGRES_DSN not set: skipping");
        return;
    }
    let db = super::open_postgres(&dsn).await.unwrap();
    db.migrate().await.expect("first migrate");
    db.migrate().await.expect("second migrate");
}

#[tokio::test]
async fn rebinds_placeholders() {
    const QUERY: &str = "SELECT a FROM t WHERE b = ? AND c = ?";
    let test = dbtest::open_test_db().await;
    let db = test.db();
    let got = db.rebind(QUERY);
    if db.is_postgres() {
        assert_eq!(got, "SELECT a FROM t WHERE b = $1 AND c = $2");
    } else {
        assert_eq!(got, QUERY);
    }
    assert_eq!(super::Driver::Sqlite.as_str(), "sqlite");
    assert_eq!(super::Driver::Postgres.as_str(), "postgres");
}

#[tokio::test]
async fn accepts_a_database_migrated_by_go() {
    // The check in handoff section 7: a database created by Go moss is accepted
    // by the Rust runner with no migration re-applied. Run with
    // KOWNIP_TEST_GO_MIGRATED_DB pointing at the Go-created moss.db.
    let Ok(path) = std::env::var("KOWNIP_TEST_GO_MIGRATED_DB") else {
        return;
    };
    let dir = tempfile::TempDir::new().unwrap();
    let copy = dir.path().join("moss.db");
    std::fs::copy(&path, &copy).unwrap();

    let db = super::open_sqlite(&copy.to_string_lossy()).await.unwrap();
    let before = applied_versions_with_time(&db).await;
    assert_eq!(before.len(), MIGRATIONS.len(), "Go applied the migrations");

    db.migrate().await.expect("Rust migrate on a Go database");
    let after = applied_versions_with_time(&db).await;
    assert_eq!(after, before, "the Rust runner re-applied a migration");

    // The schema is usable after the Rust open.
    assert_eq!(count(&db, "libraries").await, 0);
    assert_eq!(
        count(&db, "schema_migrations").await,
        MIGRATIONS.len() as i64
    );
}

async fn applied_versions_with_time(db: &Db) -> std::collections::BTreeMap<String, String> {
    let rows = db
        .fetch_all("SELECT version, applied_at FROM schema_migrations ORDER BY version")
        .await
        .unwrap();
    rows.iter()
        .map(|row| {
            (
                row.get::<String>("version").unwrap(),
                row.get::<String>("applied_at").unwrap(),
            )
        })
        .collect()
}

/// The O2 evidence: every column type moss uses round-trips on both databases,
/// with bound parameters in and typed values out.
#[tokio::test]
async fn reads_and_writes_every_column_type() {
    let test = dbtest::open_test_db().await;
    let db = test.db();

    db.query("INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, ?, 'movies', '/m', ?)")
        .bind("lib")
        .bind("Films")
        .bind(1i64)
        .execute(db)
        .await
        .unwrap();

    // TEXT, BIGINT, INTEGER, BOOLEAN, NULL and JSON stored as TEXT.
    db.query(
        "INSERT INTO movies (id, library_id, title, sort_title, year, runtime_s, adult, overview, genres, added_at, updated_at) \
         VALUES (?, ?, ?, 'dune', ?, NULL, ?, NULL, ?, ?, ?)",
    )
    .bind("mov")
    .bind("lib")
    .bind("Dune")
    .bind(2021i64)
    .bind(true)
    .bind(r#"["science fiction"]"#)
    .bind(1_700_000_000_000i64)
    .bind(1_700_000_000_000i64)
    .execute(db)
    .await
    .unwrap();

    let row = db
        .query("SELECT title, year, runtime_s, adult, overview, genres, added_at FROM movies WHERE id = 'mov'")
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(row.get::<String>("title").unwrap(), "Dune");
    assert_eq!(row.get::<i64>("year").unwrap(), 2021);
    assert_eq!(row.get::<Option<i64>>("runtime_s").unwrap(), None);
    assert!(row.get::<bool>("adult").unwrap());
    assert_eq!(row.get::<Option<String>>("overview").unwrap(), None);
    assert_eq!(
        row.get::<String>("genres").unwrap(),
        r#"["science fiction"]"#
    );
    assert_eq!(row.get::<i64>("added_at").unwrap(), 1_700_000_000_000);

    // A NULL written as a bound parameter.
    db.query("UPDATE movies SET overview = ? WHERE id = ?")
        .bind(Option::<String>::None)
        .bind("mov")
        .execute(db)
        .await
        .unwrap();
    let overview = db
        .query("SELECT overview FROM movies WHERE id = 'mov'")
        .fetch_one(db)
        .await
        .unwrap()
        .get::<Option<String>>("overview")
        .unwrap();
    assert_eq!(overview, None);

    // A second boolean column and an INTEGER through the tracks table.
    exec(
        db,
        "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) \
         VALUES ('vf', 'movie', 'mov', 'lib', 'Dune.mkv', 1, 1, 'v1', 1)",
    )
    .await
    .unwrap();
    db.query(
        "INSERT INTO tracks (id, video_file_id, type, number, is_default, is_forced, channels) VALUES (?, ?, 'audio', 1, ?, ?, ?)",
    )
    .bind("t1")
    .bind("vf")
    .bind(true)
    .bind(false)
    .bind(6i64)
    .execute(db)
    .await
    .unwrap();
    let track = db
        .query("SELECT is_default, is_forced, channels, codec FROM tracks WHERE id = 't1'")
        .fetch_one(db)
        .await
        .unwrap();
    assert!(track.get::<bool>("is_default").unwrap());
    assert!(!track.get::<bool>("is_forced").unwrap());
    assert_eq!(track.get::<i64>("channels").unwrap(), 6);
    assert_eq!(track.get::<Option<String>>("codec").unwrap(), None);
}

#[tokio::test]
async fn refuses_a_schema_from_a_newer_build() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();
    db.migrate().await.unwrap();
    db.query("INSERT INTO schema_migrations (version, applied_at) VALUES (?, CURRENT_TIMESTAMP)")
        .bind("9999_from_the_future")
        .execute(&db)
        .await
        .unwrap();

    let err = db.migrate().await.unwrap_err().to_string();
    assert!(err.contains("9999_from_the_future"), "{err}");
    assert!(err.contains("newer moss"), "{err}");
    let err = super::plan(&db).await.unwrap_err().to_string();
    assert!(err.contains("9999_from_the_future"), "{err}");
}

#[tokio::test]
async fn plan_lists_pending_migrations() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();
    let fresh = super::plan(&db).await.unwrap();
    assert_eq!(fresh.applied, 0);
    assert_eq!(fresh.pending.len(), MIGRATIONS.len());

    let (last, _) = MIGRATIONS[MIGRATIONS.len() - 1];
    for (version, body) in &MIGRATIONS[..MIGRATIONS.len() - 1] {
        apply_migration(&db, version, body).await.unwrap();
    }
    let behind = super::plan(&db).await.unwrap();
    assert_eq!(behind.applied, MIGRATIONS.len() - 1);
    assert_eq!(behind.pending, vec![last]);
}

#[tokio::test]
async fn one_off_fixups_migration_drops_their_leftovers() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();
    create_migrations_table(&db).await.unwrap();
    for (version, body) in MIGRATIONS {
        if *version == "0068_drop_one_off_fixups" {
            break;
        }
        apply_migration(&db, version, body).await.unwrap();
    }
    for query in [
        "INSERT INTO settings (key, value, updated_at) VALUES ('migration.title_art_on_metadata', '1', 1)",
        "INSERT INTO settings (key, value, updated_at) VALUES ('KOWNIP_SERVER_NAME', 'home', 1)",
    ] {
        exec(&db, query).await.unwrap_or_else(|e| panic!("{query}: {e}"));
    }
    db.migrate().await.unwrap();
    assert!(exec(&db, "SELECT 1 FROM credits_backfill_pending")
        .await
        .is_err());
    let n = scalar_i64(
        &db,
        "SELECT COUNT(*) FROM settings WHERE key = 'migration.title_art_on_metadata'",
    )
    .await;
    assert_eq!(n, 0, "the art move marker is gone");
    let n = scalar_i64(&db, "SELECT COUNT(*) FROM settings").await;
    assert_eq!(n, 1, "other settings stay");
}
