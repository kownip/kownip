//! The Go tests of `internal/storage/local`.

use std::sync::Arc;

use super::*;
use crate::ERR_NOT_FOUND;

fn write(path: &std::path::Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir");
    }
    std::fs::write(path, content).expect("write");
}

fn source(rows: &[(&str, &str, &str)]) -> Source {
    new(Arc::new(Fixed::new(rows.iter().map(|(id, root, rel)| {
        (id.to_string(), root.to_string(), rel.to_string())
    }))))
}

fn open(src: &Source, id: &str) -> crate::Result<Box<dyn vod::source::File>> {
    vod::source::Source::open(src, &Context::background(), &Id::new(id))
}

#[test]
fn open_serves_regular_files_inside_the_root_only() {
    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    let root_path = root.path().to_string_lossy().into_owned();
    write(&root.path().join("Movies").join("Dune.mkv"), "0123456789");
    write(&outside.path().join("secret.mkv"), "secret");
    std::fs::create_dir(root.path().join("dir")).expect("mkdir");

    let linked = root.path().join("linked.mkv");
    let symlinked = std::os::unix::fs::symlink(outside.path().join("secret.mkv"), &linked);
    assert!(symlinked.is_ok(), "symlinks unavailable");

    let src = source(&[
        ("ok", &root_path, "Movies/Dune.mkv"),
        ("missing", &root_path, "nope.mkv"),
        ("directory", &root_path, "dir"),
        ("dotdot", &root_path, "../secret.mkv"),
        (
            "absolute",
            &root_path,
            &outside.path().join("secret.mkv").to_string_lossy(),
        ),
        ("symlink", &root_path, "linked.mkv"),
    ]);

    for (id, want_not_found) in [
        ("ok", false),
        ("symlink", false),
        ("unknown id", true),
        ("missing", true),
        ("directory", true),
        ("dotdot", true),
        ("absolute", true),
    ] {
        match open(&src, id) {
            Err(e) => {
                assert!(want_not_found, "{id}: {e}");
                assert!(e.is(&ERR_NOT_FOUND), "{id}: err = {e}, want ErrNotFound");
            }
            Ok(file) => {
                assert!(!want_not_found, "{id}: opened a file that should not open");
                assert!(
                    !vod::source::File::version(file.as_ref()).is_empty(),
                    "{id}: empty version"
                );
                vod::source::File::close(file.as_ref()).expect("close");
            }
        }
    }
}

// --- the database-backed locator (O13) -----------------------------------

/// A SQLite file with just the two tables the locator reads, and one live and
/// one removed file.
fn locator_database() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("moss.db");
    let conn = rusqlite::Connection::open(&path).expect("open");
    conn.execute_batch(
        "CREATE TABLE libraries (id TEXT PRIMARY KEY, root_path TEXT NOT NULL);
         CREATE TABLE video_files (id TEXT PRIMARY KEY, library_id TEXT NOT NULL, rel_path TEXT NOT NULL, removed_at INTEGER);
         INSERT INTO libraries (id, root_path) VALUES ('lib', '/media/films');
         INSERT INTO video_files (id, library_id, rel_path, removed_at) VALUES ('a', 'lib', 'Dune (2021).mkv', NULL);
         INSERT INTO video_files (id, library_id, rel_path, removed_at) VALUES ('b', 'lib', 'Gone (2000).mkv', 123);",
    )
    .expect("schema");
    let dsn = path.to_string_lossy().into_owned();
    (dir, dsn)
}

#[test]
fn the_database_locator_resolves_live_files_only() {
    let (_dir, dsn) = locator_database();
    let locator = DbLocator::new("sqlite", &dsn).expect("locator");
    let (root, rel) = locator.locate("a").expect("live file");
    assert_eq!(root, "/media/films");
    assert_eq!(rel, "Dune (2021).mkv");
    assert!(locator.locate("b").is_err(), "a removed file is not found");
    let error = locator.locate("nope").expect_err("unknown id");
    assert!(error.is(&crate::ERR_NOT_FOUND), "{error:?}");
}
