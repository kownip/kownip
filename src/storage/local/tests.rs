//! The Go tests of `internal/storage/local`.

use std::sync::Arc;

use super::*;
use crate::vodengine::ERR_NOT_FOUND;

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

fn open(src: &Source, id: &str) -> crate::vodengine::Result<Box<dyn vod::source::File>> {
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

#[test]
fn file_contents_match_the_bytes_on_disk() {
    let root = tempfile::tempdir().expect("root");
    let root_path = root.path().to_string_lossy().into_owned();
    write(&root.path().join("a.mkv"), "0123456789");
    let src = source(&[("a", &root_path, "a.mkv")]);
    let file = open(&src, "a").expect("open");

    assert_eq!(vod::source::File::size(file.as_ref()), 10);
    let age = vod::source::File::mod_time(file.as_ref());
    assert!(
        age.after(&vod::gotime::Time::now().add_nanos(-60_000_000_000)),
        "ModTime = {age:?}, want recent"
    );

    let mut buf = [0u8; 4];
    let (n, err) = vod::source::File::read_at(file.as_ref(), &mut buf, 3);
    assert!(err.is_none(), "{err:?}");
    assert_eq!(std::str::from_utf8(&buf[..n]).expect("utf8"), "3456");

    // The contract requires an error on a short read.
    let (n, err) = vod::source::File::read_at(file.as_ref(), &mut [0u8; 4], 8);
    assert!(err.is_some(), "short read reported no error");
    assert_eq!(n, 2, "short read returned {n} bytes, want 2");
}

#[test]
fn version_changes_when_the_content_or_identity_does() {
    let root = tempfile::tempdir().expect("root");
    let path = root.path().join("a.mkv");
    let root_path = root.path().to_string_lossy().into_owned();
    write(&path, "aaaa");
    let src = source(&[("a", &root_path, "a.mkv")]);
    let version = || {
        let file = open(&src, "a").expect("open");
        let v = vod::source::File::version(file.as_ref());
        vod::source::File::close(file.as_ref()).expect("close");
        v
    };

    let first = version();
    assert_eq!(version(), first, "Version changed without a write");

    // Same size, later mtime.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .and_then(|f| f.set_modified(later))
        .expect("chtimes");
    let touched = version();
    assert_ne!(
        touched, first,
        "Version did not change when only mtime changed"
    );

    // Different size.
    write(&path, "aaaaaaaa");
    let resized = version();
    assert_ne!(
        resized, touched,
        "Version did not change when the size changed"
    );

    // A new inode (copy, then rename over) with the same size and mtime: the
    // same version, as after a FUSE remount renumbers inodes.
    let mtime = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .expect("mtime");
    let ino = || std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&path).expect("stat"));
    let old_ino = ino();
    let copy = root.path().join("a.mkv.tmp");
    std::fs::copy(&path, &copy).expect("copy");
    std::fs::File::options()
        .write(true)
        .open(&copy)
        .and_then(|f| f.set_modified(mtime))
        .expect("chtimes");
    std::fs::rename(&copy, &path).expect("rename");
    assert_ne!(ino(), old_ino, "the inode did not change");
    assert_eq!(version(), resized, "Version changed with only the inode");
}

#[test]
fn legacy_versions_match_on_size_and_mtime() {
    use super::version::is_legacy_of;
    assert!(is_legacy_of(
        "10-1700000000123456789-66306-4242",
        "10-1700000000123456789"
    ));
    assert!(is_legacy_of("10--5-1-2", "10--5"), "mtime before the epoch");
    assert!(
        !is_legacy_of("10-1700000000123456789", "10-1700000000123456789"),
        "already current"
    );
    assert!(!is_legacy_of(
        "11-1700000000123456789-1-2",
        "10-1700000000123456789"
    ));
    assert!(
        !is_legacy_of("10-17000000001234567890-1-2", "10-1700000000123456789"),
        "mtime prefix"
    );
    assert!(!is_legacy_of(
        "10-1700000000123456789-1",
        "10-1700000000123456789"
    ));
    assert!(!is_legacy_of(
        "10-1700000000123456789-1-2-3",
        "10-1700000000123456789"
    ));
    assert!(!is_legacy_of(
        "10-1700000000123456789-a-2",
        "10-1700000000123456789"
    ));
    assert!(!is_legacy_of("usenet-abc-10", "10-1"));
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
    assert!(error.is(&crate::vodengine::ERR_NOT_FOUND), "{error:?}");
}

#[test]
fn the_database_locator_serves_concurrent_lookups_from_its_pool() {
    let (_dir, dsn) = locator_database();
    let locator = std::sync::Arc::new(DbLocator::new("sqlite", &dsn).expect("locator"));
    let mut threads = Vec::new();
    for _ in 0..POOL_SIZE * 2 {
        let locator = std::sync::Arc::clone(&locator);
        threads.push(std::thread::spawn(move || {
            for _ in 0..20 {
                let (root, rel) = locator.locate("a").expect("live file");
                assert_eq!(
                    (root.as_str(), rel.as_str()),
                    ("/media/films", "Dune (2021).mkv")
                );
            }
        }));
    }
    for thread in threads {
        thread.join().expect("thread");
    }
}

#[test]
fn the_database_locator_rejects_an_unknown_driver_and_an_empty_dsn() {
    assert!(matches!(
        DbLocator::new("mysql", "whatever"),
        Err(LocatorError::UnsupportedDriver(_))
    ));
    assert!(matches!(
        DbLocator::new("sqlite", ""),
        Err(LocatorError::EmptyDsn(_))
    ));
}
