//! Tests of the migration runner and of the migrations in `migrations/`.
//!
//! They run on SQLite, or on Postgres when `KOWNIP_TEST_POSTGRES_DSN` is set
//! (`dbtest`). A test that needs a migration the repo does not have yet adds
//! one of its own to the list it passes to `migrate_with`, so a new real
//! migration needs no new runner test. What a real migration needs is a test
//! like [`a_pending_migration_runs_on_a_database_with_rows`], written against
//! its own SQL, when it moves or converts data.

use std::path::Path;

use super::dbtest;
use super::migrate::checksum;
use super::{migrate_with, plan_with, Db, MIGRATIONS};

/// The SHA-256 of every migration that has been merged to `main`. A migration
/// is never edited after that: a server that applied it has recorded this
/// checksum and refuses the build otherwise. To change the schema, add the
/// next numbered file and its line here. When a squash replaces migrations
/// with a new baseline, replace their lines with the baseline's.
const FROZEN: &[(&str, &str)] = &[
    (
        "0001_baseline",
        "090b432cc7179d7debb54bc5a6ad66b7117dc1cdaea21aa45b8d2bd9beea6d6d",
    ),
    (
        "0002_image_origin",
        "0e1896a54dd3ea48185cf86fa175a5eb608573477e7ddb74e3bbc9243493ac8b",
    ),
];

type Migrations = Vec<(&'static str, &'static str)>;

/// The real migrations followed by `extra`.
fn with(extra: &[(&'static str, &'static str)]) -> Migrations {
    MIGRATIONS
        .iter()
        .copied()
        .chain(extra.iter().copied())
        .collect()
}

async fn exec(db: &Db, query: &str) {
    db.execute(query).await.unwrap();
}

/// A migration that was merged is byte for byte what it was. This is the test
/// that fails when someone edits `0001_baseline.sql` in place, with the next
/// step in its message.
#[test]
fn applied_migrations_never_change() {
    for (version, body) in MIGRATIONS {
        let actual = checksum(body);
        match FROZEN.iter().find(|(v, _)| v == version) {
            Some((_, pinned)) => assert_eq!(
                *pinned, actual,
                "migration {version} changed. A migration that was merged is never edited: \
                 a server that applied it refuses a build whose copy differs. Put the change in \
                 the next numbered file (`migrations/NNNN_<what>.sql`) and register it in \
                 MIGRATIONS."
            ),
            None => panic!(
                "migration {version} is not pinned. Add this line to FROZEN once it is merged: \
                 (\"{version}\", \"{actual}\"),"
            ),
        }
    }
    for (version, _) in FROZEN {
        assert!(
            MIGRATIONS.iter().any(|(v, _)| v == version),
            "FROZEN pins {version}, which MIGRATIONS does not have. After a squash, drop the \
             lines of the migrations it replaced."
        );
    }
}

/// `MIGRATIONS` lists exactly the files in `migrations/`, numbered 0001 upward
/// with no gap, so a file that was added but not registered (it would never
/// run) and a misnumbered one fail here.
#[test]
fn migration_files_match_the_registry() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../migrations");
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".sql"))
        .map(|name| name.trim_end_matches(".sql").to_string())
        .collect();
    files.sort();
    let registered: Vec<&str> = MIGRATIONS.iter().map(|(version, _)| *version).collect();
    assert_eq!(
        files, registered,
        "migrations/ and MIGRATIONS differ: register each new file, in order, in migrate.rs"
    );
    for (index, version) in registered.iter().enumerate() {
        let number = version.split('_').next().unwrap();
        assert_eq!(
            number,
            format!("{:04}", index + 1),
            "{version}: migrations are numbered 0001, 0002, ... with no gap"
        );
    }
}

/// A pending migration runs on a database that already holds rows, keeps them
/// and records itself once. It is the pattern for a real data-moving
/// migration: build the database at the previous version, insert rows that
/// the migration must carry over, migrate, and check those rows.
#[tokio::test]
async fn a_pending_migration_runs_on_a_database_with_rows() {
    let test = dbtest::open_empty_db().await;
    let db = test.db();
    migrate_with(db, MIGRATIONS).await.unwrap();
    exec(
        db,
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lib', 'Films', 'movies', '/m', 1)",
    )
    .await;
    exec(
        db,
        "INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) VALUES ('mov', 'lib', 'Dune', 'dune', 1, 0)",
    )
    .await;

    // Adds a column, then fills it from the old rows.
    let all = with(&[(
        "0002_test_movie_note",
        "ALTER TABLE movies ADD COLUMN note TEXT NOT NULL DEFAULT 'none';\n\
         UPDATE movies SET note = 'carried over: ' || title;",
    )]);
    let plan = plan_with(db, &all).await.unwrap();
    assert_eq!(plan.applied, MIGRATIONS.len());
    assert_eq!(plan.pending, ["0002_test_movie_note"]);

    migrate_with(db, &all).await.unwrap();
    let row = db
        .query("SELECT title, note FROM movies WHERE id = 'mov'")
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(row.get::<String>("title").unwrap(), "Dune");
    assert_eq!(row.get::<String>("note").unwrap(), "carried over: Dune");

    // Recorded once: a second run applies nothing and the plan is empty.
    migrate_with(db, &all).await.unwrap();
    let recorded = db
        .fetch_all("SELECT version FROM schema_migrations")
        .await
        .unwrap();
    assert_eq!(recorded.len(), all.len());
    assert!(plan_with(db, &all).await.unwrap().pending.is_empty());
}

/// 0002 keeps every stored image and marks it as provider art; frame art is
/// refused under any other name.
#[tokio::test]
async fn image_origin_keeps_stored_images_as_provider_art() {
    let test = dbtest::open_empty_db().await;
    let db = test.db();
    migrate_with(db, &MIGRATIONS[..1]).await.unwrap();
    exec(
        db,
        "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at) \
         VALUES ('img', 'movie', 'mov', 'poster', 'images/mov/poster.jpg', 1)",
    )
    .await;
    migrate_with(db, MIGRATIONS).await.unwrap();
    let row = db
        .query("SELECT file_path, origin FROM images WHERE id = 'img'")
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(
        row.get::<String>("file_path").unwrap(),
        "images/mov/poster.jpg"
    );
    assert_eq!(row.get::<String>("origin").unwrap(), "provider");
    exec(
        db,
        "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at, origin) \
         VALUES ('frame', 'movie', 'mov', 'poster', 'images/mov/frame-poster.jpg', 2, 'frame')",
    )
    .await;
    assert!(db
        .execute(
            "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at, origin) \
             VALUES ('bad', 'movie', 'mov', 'poster', 'x.jpg', 3, 'guess')"
        )
        .await
        .is_err());
}

/// A migration that fails halfway leaves no trace: not its first statement,
/// not its row in `schema_migrations`. The next start tries it again.
#[tokio::test]
async fn a_failing_migration_changes_nothing() {
    let test = dbtest::open_empty_db().await;
    let db = test.db();
    migrate_with(db, MIGRATIONS).await.unwrap();

    let broken = with(&[(
        "0002_test_half_done",
        "CREATE TABLE half_done (id INTEGER);\nINSERT INTO no_such_table VALUES (1);",
    )]);
    let err = migrate_with(db, &broken).await.unwrap_err().to_string();
    assert!(err.contains("0002_test_half_done"), "{err}");

    assert!(
        db.fetch_all("SELECT id FROM half_done").await.is_err(),
        "the first statement of a failed migration was kept"
    );
    let plan = plan_with(db, &broken).await.unwrap();
    assert_eq!(plan.pending, ["0002_test_half_done"]);
    assert_eq!(plan.applied, MIGRATIONS.len());
}

/// A database that applied a migration refuses a build whose copy of it
/// differs, and the message says what to do (not "recreate your data").
#[tokio::test]
async fn an_edited_applied_migration_is_refused() {
    let test = dbtest::open_empty_db().await;
    let db = test.db();
    let applied = with(&[("0002_test_edit", "CREATE TABLE edit_me (id INTEGER)")]);
    migrate_with(db, &applied).await.unwrap();

    let edited = with(&[(
        "0002_test_edit",
        "CREATE TABLE edit_me (id INTEGER, extra TEXT)",
    )]);
    for err in [
        migrate_with(db, &edited).await.unwrap_err().to_string(),
        plan_with(db, &edited).await.unwrap_err().to_string(),
    ] {
        assert!(err.contains("0002_test_edit"), "{err}");
        assert!(err.contains("never edited"), "{err}");
        assert!(err.contains("next numbered migration"), "{err}");
    }
}

/// Upgrading step by step, as a server does across builds, ends at the schema
/// that applying everything at once gives. With a real second migration this
/// compares every split of the real list; today it adds a test migration so
/// the comparison has a step to take.
#[tokio::test]
async fn upgrading_in_steps_matches_applying_all_at_once() {
    let all = with(&[(
        "0002_test_marker",
        "CREATE TABLE step_marker (id INTEGER PRIMARY KEY, n INTEGER NOT NULL DEFAULT 0);\n\
         CREATE INDEX step_marker_n ON step_marker (n);",
    )]);

    let whole = dbtest::open_empty_db().await;
    migrate_with(whole.db(), &all).await.unwrap();
    let expected = schema(whole.db()).await;
    assert!(
        expected.iter().any(|line| line.contains("step_marker_n")),
        "the schema listing misses an index: {expected:?}"
    );

    for cut in 1..all.len() {
        let stepped = dbtest::open_empty_db().await;
        migrate_with(stepped.db(), &all[..cut]).await.unwrap();
        migrate_with(stepped.db(), &all).await.unwrap();
        assert_eq!(
            schema(stepped.db()).await,
            expected,
            "upgrading from the first {cut} migration(s) differs from applying all {}",
            all.len()
        );
    }
}

/// The tables, columns and indexes of a database as sorted text lines, the
/// same for two databases that have the same schema.
async fn schema(db: &Db) -> Vec<String> {
    let query = if db.is_postgres() {
        "SELECT (table_name || '.' || column_name || ' ' || data_type || ' ' || is_nullable \
                 || ' ' || COALESCE(column_default, ''))::text AS line \
         FROM information_schema.columns WHERE table_schema = current_schema() \
         UNION ALL \
         SELECT ('index ' || tablename || '.' || indexname)::text AS line \
         FROM pg_indexes WHERE schemaname = current_schema()"
    } else {
        "SELECT (type || ' ' || name || ' ' || COALESCE(sql, '')) AS line \
         FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'"
    };
    let mut lines: Vec<String> = db
        .fetch_all(query)
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<String>("line").unwrap())
        .collect();
    lines.sort();
    lines
}
