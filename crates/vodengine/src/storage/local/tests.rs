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
         CREATE TABLE video_files (id TEXT PRIMARY KEY, library_id TEXT NOT NULL, rel_path TEXT NOT NULL, mtime_ms INTEGER NOT NULL DEFAULT 0, removed_at INTEGER);
         CREATE TABLE stream_sources (file_id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, size INTEGER NOT NULL, job_id TEXT, layout_key TEXT, torrent_hash TEXT, torrent_file INTEGER, client_id TEXT);
         INSERT INTO libraries (id, root_path) VALUES ('lib', '/media/films');
         INSERT INTO video_files (id, library_id, rel_path, removed_at) VALUES ('a', 'lib', 'Dune (2021).mkv', NULL);
         INSERT INTO video_files (id, library_id, rel_path, removed_at) VALUES ('b', 'lib', 'Gone (2000).mkv', 123);
         INSERT INTO video_files (id, library_id, rel_path, mtime_ms, removed_at) VALUES ('u', 'lib', 'Up (2009).mkv', 1700000000000, NULL);
         INSERT INTO stream_sources VALUES ('u', 'usenet', 'Up.2009.mkv', 4000, 'job-1', 'abc123', NULL, NULL, 'od');
         INSERT INTO video_files (id, library_id, rel_path, removed_at) VALUES ('t', 'lib', 'Tide (2010).mkv', NULL);
         INSERT INTO stream_sources VALUES ('t', 'torrent', 'dir/Tide.mkv', 900, NULL, NULL, 'feed', 2, NULL);",
    )
    .expect("schema");
    let dsn = path.to_string_lossy().into_owned();
    (dir, dsn)
}

#[test]
fn the_database_locator_resolves_live_files_only() {
    let (_dir, dsn) = locator_database();
    let locator = DbLocator::new("sqlite", &dsn).expect("locator");
    let at = locator.locate("a").expect("live file");
    assert_eq!(at.root, "/media/films");
    assert_eq!(at.rel, "Dune (2021).mkv");
    assert_eq!(at.stream, None);
    assert!(locator.locate("b").is_err(), "a removed file is not found");
    let error = locator.locate("nope").expect_err("unknown id");
    assert!(error.is(&crate::ERR_NOT_FOUND), "{error:?}");
}

#[test]
fn the_database_locator_returns_on_demand_streams() {
    use crate::storage::stream::OnDemand;
    let (_dir, dsn) = locator_database();
    let locator = DbLocator::new("sqlite", &dsn).expect("locator");
    let at = locator.locate("u").expect("usenet file");
    assert_eq!(at.rel, "Up (2009).mkv");
    assert_eq!(at.mtime_ms, 1_700_000_000_000);
    assert_eq!(
        at.stream,
        Some(OnDemand::Usenet {
            file_id: "u".into(),
            layout_key: "abc123".into(),
            size: 4000,
            name: "Up.2009.mkv".into(),
            job: Some("job-1".into()),
            client: Some("od".into()),
        })
    );
    assert_eq!(
        locator.locate("t").expect("torrent file").stream,
        Some(OnDemand::Torrent {
            hash: "feed".into(),
            file: 2,
            size: 900,
            name: "dir/Tide.mkv".into(),
            client: None,
        })
    );
}

/// vod reads back the probe the scan stored (`video_file_media`): the JSON
/// of its own `MediaInfo`, with each track's last frame. A file with no
/// stored probe has none; a stored probe that is not a `MediaInfo` is an
/// error, not a probe without last frames.
#[test]
fn the_database_locator_reads_back_stored_probes() {
    use vod::api::{LastFrameStart, MediaInfo, ProbeStore, Track};
    let (_dir, dsn) = locator_database();
    let stored = MediaInfo {
        version: "v1".into(),
        tracks: vec![
            Track {
                index: 0,
                track_type: "video".into(),
                last_frame_start: Some(LastFrameStart::At {
                    ticks: 15917,
                    timescale: 1000,
                }),
                ..Track::default()
            },
            Track {
                index: 1,
                track_type: "audio".into(),
                last_frame_start: Some(LastFrameStart::NoFrames),
                ..Track::default()
            },
        ],
        ..MediaInfo::default()
    };
    let conn = rusqlite::Connection::open(&dsn).expect("open");
    conn.execute_batch(
        "CREATE TABLE video_file_media (file_id TEXT PRIMARY KEY, media_info TEXT NOT NULL);",
    )
    .expect("schema");
    for (id, json) in [
        ("a", serde_json::to_string(&stored).expect("encode")),
        ("t", "not json".to_string()),
    ] {
        conn.execute(
            "INSERT INTO video_file_media (file_id, media_info) VALUES (?1, ?2)",
            rusqlite::params![id, json],
        )
        .expect("insert");
    }
    let locator = DbLocator::new("sqlite", &dsn).expect("locator");
    assert_eq!(
        locator.get(&Id::new("a")).expect("stored probe"),
        Some(stored)
    );
    assert_eq!(locator.get(&Id::new("u")).expect("no probe"), None);
    let error = locator.get(&Id::new("t")).expect_err("a broken probe");
    assert!(error.to_string().contains("stored probe"), "{error}");
}
