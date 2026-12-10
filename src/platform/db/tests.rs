//! Ports of `internal/platform/db/db_test.go` and `rebind_test.go`, plus the
//! evidence tests for the `sqlx::Any` decision (handoff O2).

use super::dbtest;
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

/// The images table takes only the kinds moss stores; a fresh database
/// refuses any other kind.
#[tokio::test]
async fn refuses_an_image_of_unknown_kind() {
    let db = dbtest::open_test_db().await;
    let insert = |id: &'static str, kind: &'static str| {
        db.query(
            "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at) \
             VALUES (?, 'movie', 'mov', ?, 'x.jpg', 1)",
        )
        .bind(id)
        .bind(kind)
    };
    insert("poster", "poster")
        .execute(&db)
        .await
        .expect("poster");
    assert!(
        insert("portrait", "portrait").execute(&db).await.is_err(),
        "an image of kind 'portrait' was accepted"
    );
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
async fn refuses_a_schema_with_unknown_migrations() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();
    db.migrate().await.unwrap();
    db.query(
        "INSERT INTO schema_migrations (version, applied_at, checksum) \
         VALUES (?, CURRENT_TIMESTAMP, '')",
    )
    .bind("9999_from_the_future")
    .execute(&db)
    .await
    .unwrap();

    let err = db.migrate().await.unwrap_err().to_string();
    assert!(err.contains("9999_from_the_future"), "{err}");
    assert!(err.contains("different moss build"), "{err}");
    let err = super::plan(&db).await.unwrap_err().to_string();
    assert!(err.contains("9999_from_the_future"), "{err}");
}

/// Replaces `schema_migrations` with the shape older builds made (no
/// `checksum` column), holding `rows`, and checks that `migrate` and `plan`
/// refuse the database as another build's.
async fn assert_refuses_an_old_shape(db: &Db, rows: &[&str]) {
    exec(db, "DROP TABLE IF EXISTS schema_migrations")
        .await
        .unwrap();
    exec(
        db,
        "CREATE TABLE schema_migrations (version TEXT PRIMARY KEY, applied_at TEXT NOT NULL)",
    )
    .await
    .unwrap();
    for version in rows {
        db.query(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?, CURRENT_TIMESTAMP)",
        )
        .bind(*version)
        .execute(db)
        .await
        .unwrap();
    }
    for err in [
        db.migrate().await.unwrap_err().to_string(),
        super::plan(db).await.unwrap_err().to_string(),
    ] {
        assert!(err.contains("different moss build"), "{rows:?}: {err}");
        assert!(err.contains("./dev reset"), "{rows:?}: {err}");
        for version in rows {
            assert!(err.contains(version), "{rows:?}: {err}");
        }
        if rows.is_empty() {
            assert!(
                err.contains("schema_migrations has no checksum column"),
                "{err}"
            );
        }
    }
}

/// A database from before the baseline (its `schema_migrations` records
/// `0001_init` and has no checksum column) is refused with the reset
/// message, and so is an empty table of that shape, rather than failing on
/// the missing column.
#[tokio::test]
async fn refuses_a_database_from_before_the_checksum_column() {
    for rows in [&["0001_init"][..], &[][..]] {
        let db = open(&Config {
            db_driver: "sqlite".to_string(),
            db_dsn: ":memory:".to_string(),
            ..Config::default()
        })
        .await
        .unwrap();
        assert_refuses_an_old_shape(&db, rows).await;

        // On Postgres when the suite runs against it.
        if !std::env::var(dbtest::ENV_POSTGRES_DSN)
            .unwrap_or_default()
            .is_empty()
        {
            let db = dbtest::open_test_db().await;
            assert_refuses_an_old_shape(&db, rows).await;
        }
    }
}

#[tokio::test]
async fn migrates_postgres() {
    let dsn = std::env::var(dbtest::ENV_POSTGRES_DSN).unwrap_or_default();
    if dsn.is_empty() {
        eprintln!("KOWNIP_TEST_POSTGRES_DSN not set: skipping");
        return;
    }
    // A schema of its own, migrated once by dbtest; a second run applies
    // nothing.
    let db = dbtest::open_test_db().await;
    db.migrate().await.expect("second migrate");
    assert_applied(&db).await;
}

#[tokio::test]
async fn plan_lists_pending_migrations() {
    const NEXT: (&str, &str) = ("0002_test_marker", "CREATE TABLE test_marker (id INTEGER)");
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();
    let mut migrations = MIGRATIONS.to_vec();
    migrations.push(NEXT);

    let fresh = super::plan_with(&db, &migrations).await.unwrap();
    assert_eq!(fresh.applied, 0);
    assert_eq!(fresh.pending.len(), migrations.len());

    db.migrate().await.unwrap();
    let behind = super::plan_with(&db, &migrations).await.unwrap();
    assert_eq!(behind.applied, MIGRATIONS.len());
    assert_eq!(behind.pending, vec![NEXT.0]);

    super::migrate_with(&db, &migrations).await.unwrap();
    let current = super::plan_with(&db, &migrations).await.unwrap();
    assert_eq!(current.applied, migrations.len());
    assert!(current.pending.is_empty());
}

/// A database whose recorded checksum differs from the embedded migration's
/// was made from another version of it, and is refused.
async fn assert_refuses_a_changed_migration(db: &Db) {
    db.query("UPDATE schema_migrations SET checksum = ? WHERE version = ?")
        .bind("0000")
        .bind(MIGRATIONS[0].0)
        .execute(db)
        .await
        .unwrap();
    let want = format!(
        "the database was made from a different version of migration {}",
        MIGRATIONS[0].0
    );
    let err = db.migrate().await.unwrap_err().to_string();
    assert!(err.contains(&want), "{err}");
    assert!(err.contains("./dev reset"), "{err}");
    let err = super::plan(db).await.unwrap_err().to_string();
    assert!(err.contains(&want), "{err}");
}

#[tokio::test]
async fn refuses_a_database_made_from_a_changed_migration() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();
    db.migrate().await.unwrap();
    assert_refuses_a_changed_migration(&db).await;

    // On Postgres when the suite runs against it.
    if !std::env::var(dbtest::ENV_POSTGRES_DSN)
        .unwrap_or_default()
        .is_empty()
    {
        let db = dbtest::open_test_db().await;
        assert_refuses_a_changed_migration(&db).await;
    }
}
