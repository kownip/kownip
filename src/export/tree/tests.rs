//! The export tree's naming rules, and [`load`] over a real catalog.

use super::*;

fn library(id: &str, name: &str) -> Library {
    Library {
        id: id.to_string(),
        name: name.to_string(),
    }
}

fn file(id: &str, library_id: &str, rel: &str, marker_name: Option<&str>) -> File {
    File {
        id: id.to_string(),
        library_id: library_id.to_string(),
        rel_path: rel.to_string(),
        size: 1234,
        mtime: Timestamp(5_000),
        version: "v1".to_string(),
        removed: false,
        marker_name: marker_name.map(str::to_string),
    }
}

#[test]
fn a_marker_takes_the_extension_of_its_release_name() {
    for (rel, inner, want) in [
        (
            "Film (2021)/Film (2021).kownip-stream",
            Some("Rel/film.2021.mkv"),
            "Film (2021)/Film (2021).mkv",
        ),
        (
            "Show/Season 01/Show - S01E01.KOWNIP-STREAM",
            Some("a\\b.MP4"),
            "Show/Season 01/Show - S01E01.MP4",
        ),
        ("Film.kownip-stream", Some("x.webm"), "Film.webm"),
        // The stem already carries the extension.
        ("Film.mkv.kownip-stream", Some("x.mkv"), "Film.mkv"),
        // An empty stem takes the release name.
        ("Dir/.kownip-stream", Some("dir/inner.mp4"), "Dir/inner.mp4"),
        // A file that is not a marker keeps its path.
        (
            "Film (2021)/Film (2021).avi",
            None,
            "Film (2021)/Film (2021).avi",
        ),
    ] {
        assert_eq!(export_rel(rel, inner), want, "{rel} over {inner:?}");
    }
}

#[test]
fn a_marker_without_a_known_video_extension_gets_mkv() {
    for (rel, inner) in [
        ("Film.kownip-stream", Some("noext")),
        ("Film.kownip-stream", Some("film.nfo")),
        ("Film.kownip-stream", Some(".mkv")),
        ("Film.kownip-stream", None),
    ] {
        assert_eq!(export_rel(rel, inner), "Film.mkv", "{inner:?}");
    }
    assert_eq!(export_rel(".kownip-stream", None), "stream.mkv");
}

#[test]
fn unsafe_characters_and_trailing_dots_are_replaced() {
    assert_eq!(safe_name("Films: A/B \\ C*?\"<>|"), "Films_ A_B _ C______");
    assert_eq!(safe_name("Tab\there"), "Tab_here");
    assert_eq!(safe_name("Docs. . "), "Docs");
    assert_eq!(safe_name("..."), "_");
    assert_eq!(safe_name(""), "_");
    assert_eq!(safe_name("Films"), "Films");
    assert_eq!(safe_name("Amélie"), "Amélie");
}

#[test]
fn windows_reserved_names_are_changed() {
    assert_eq!(safe_name("CON"), "CON_");
    assert_eq!(safe_name("nul"), "nul_");
    assert_eq!(safe_name("Com1.films"), "Com1_.films");
    assert_eq!(safe_name("LPT9"), "LPT9_");
    assert_eq!(safe_name("Console"), "Console");
    assert_eq!(safe_name("COM10"), "COM10");
}

#[test]
fn duplicate_safe_names_are_numbered_by_id() {
    let folders = library_folders(&[
        library("c", "Films"),
        library("a", "Films"),
        library("b", "films?"),
        library("d", "FILMS"),
        library("e", "Films_ (2)"),
    ]);
    assert_eq!(folders["a"], "Films");
    assert_eq!(folders["b"], "films_");
    assert_eq!(folders["c"], "Films (2)");
    assert_eq!(folders["d"], "FILMS (3)");
    assert_eq!(folders["e"], "Films_ (2)");

    // A numbered name that is already taken moves on.
    let folders = library_folders(&[
        library("a", "Films (2)"),
        library("b", "Films"),
        library("c", "Films"),
    ]);
    assert_eq!(folders["a"], "Films (2)");
    assert_eq!(folders["b"], "Films");
    assert_eq!(folders["c"], "Films (3)");
}

#[test]
fn entries_skip_removed_files_and_keep_the_recorded_size() {
    let mut gone = file("f2", "lib", "Gone.mkv", None);
    gone.removed = true;
    let mut marker = file(
        "f3",
        "lib",
        "Heat (1995).kownip-stream",
        Some("Heat.1995.mp4"),
    );
    marker.size = 9_000_000_000;
    let tree = entries(
        &[library("lib", "Films:")],
        &[
            file("f1", "lib", "Alien (1979)/Alien (1979).mkv", None),
            gone,
            marker,
            file("f4", "unknown-library", "x.mkv", None),
        ],
    );
    assert_eq!(
        tree,
        vec![
            Entry {
                file_id: "f1".into(),
                path: "Films_/Alien (1979)/Alien (1979).mkv".into(),
                size: 1234,
                modified: Timestamp(5_000),
                version: "v1".into(),
                library_id: "lib".into(),
                on_demand: false,
            },
            Entry {
                file_id: "f3".into(),
                path: "Films_/Heat (1995).mp4".into(),
                size: 9_000_000_000,
                modified: Timestamp(5_000),
                version: "v1".into(),
                library_id: "lib".into(),
                on_demand: true,
            },
        ]
    );
    assert_eq!(tree[1].name(), "Heat (1995).mp4");
}

/// A catalog with library "Films" for the database tests: a store, the
/// library id and a movie id to own files.
async fn catalog_fixture() -> (
    moss_platform::db::dbtest::TestDb,
    crate::catalog::Store,
    String,
    String,
) {
    use crate::catalog::{self, Store};

    let db = moss_platform::db::dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    let mut lib = catalog::Library {
        name: "Films".to_string(),
        kind: catalog::KIND_MOVIES.to_string(),
        root_path: "/nowhere/films".to_string(),
        ..catalog::Library::default()
    };
    store.create_library(&mut lib).await.expect("library");
    let mut movie = catalog::Movie {
        library_id: lib.id.clone(),
        title: "Heat".to_string(),
        sort_title: "heat".to_string(),
        ..catalog::Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    (db, store, lib.id, movie.id)
}

/// Saves a live file at `rel` with time `mtime`; returns its id.
async fn save(
    store: &crate::catalog::Store,
    lib: &str,
    movie: &str,
    rel: &str,
    mtime: i64,
) -> String {
    let mut file = crate::catalog::VideoFile {
        owner_kind: crate::catalog::OWNER_MOVIE.to_string(),
        owner_id: movie.to_string(),
        library_id: lib.to_string(),
        rel_path: rel.to_string(),
        size: 7,
        mtime: Timestamp(mtime),
        version: format!("v-{rel}"),
        ..crate::catalog::VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("save");
    file.id
}

/// [`load`] reads the catalog and the marker names `stream_sources` keeps
/// (the scan records them); a marker with no row yet gets `.mkv`. No
/// marker file exists: the tree never reads one.
#[tokio::test]
async fn load_reads_the_catalog_and_the_marker_names() {
    use moss_vodengine::storage::stream::Marker;

    let (db, store, lib, movie) = catalog_fixture().await;
    let streamed = save(&store, &lib, &movie, "Heat (1995).kownip-stream", 42_000).await;
    let unseeded = save(&store, &lib, &movie, "Ronin (1998).kownip-stream", 43_000).await;
    let removed = save(&store, &lib, &movie, "Old.mkv", 44_000).await;
    store
        .mark_file_removed(&removed, Timestamp(50_000))
        .await
        .expect("remove");
    let marker = Marker::Torrent {
        hash: "abc".into(),
        file: 0,
        size: 777,
        name: "Heat.1995.1080p/heat.1995.mp4".into(),
    };
    moss_vodengine::storage::stream_sources::record(db.db(), &streamed, &marker, 1)
        .await
        .expect("record");

    let tree = load(db.db()).await.expect("load");
    let paths: Vec<(&str, &str)> = tree
        .iter()
        .map(|e| (e.file_id.as_str(), e.path.as_str()))
        .collect();
    assert_eq!(
        paths,
        vec![
            (streamed.as_str(), "Films/Heat (1995).mp4"),
            (unseeded.as_str(), "Films/Ronin (1998).mkv"),
        ]
    );
    assert!(tree.iter().all(|e| e.on_demand && e.size == 7));
}

/// [`folder`] lists one folder from the rows under it: the files directly
/// in it and each subfolder once, with the newest time under it. Rows
/// outside the prefix, including a sibling whose name only starts the
/// same, a removed file and another library, are not part of it.
#[tokio::test]
async fn a_folder_reads_only_the_rows_under_it() {
    let (db, store, lib, movie) = catalog_fixture().await;
    let mut other = crate::catalog::Library {
        name: "Other".to_string(),
        kind: crate::catalog::KIND_MOVIES.to_string(),
        root_path: "/nowhere/other".to_string(),
        ..crate::catalog::Library::default()
    };
    store.create_library(&mut other).await.expect("library");
    let top = save(&store, &lib, &movie, "Top.mkv", 1_000).await;
    let direct = save(&store, &lib, &movie, "Show/Pilot.mkv", 2_000).await;
    save(&store, &lib, &movie, "Show/Season 1/E01.mkv", 3_000).await;
    save(&store, &lib, &movie, "Show/Season 1/E02.mkv", 5_000).await;
    save(&store, &lib, &movie, "Show/Season 2/E01.mkv", 4_000).await;
    save(&store, &lib, &movie, "Show 2/E01.mkv", 9_000).await;
    save(&store, &lib, &movie, "Show_/E01.mkv", 9_000).await;
    save(&store, &lib, &movie, "Show%/E01.mkv", 9_000).await;
    let gone = save(&store, &lib, &movie, "Show/Gone.mkv", 9_000).await;
    store
        .mark_file_removed(&gone, Timestamp(10_000))
        .await
        .expect("remove");
    let mut elsewhere = crate::catalog::VideoFile {
        owner_kind: crate::catalog::OWNER_MOVIE.to_string(),
        owner_id: movie.clone(),
        library_id: other.id.clone(),
        rel_path: "Show/Else.mkv".to_string(),
        version: "v".to_string(),
        ..crate::catalog::VideoFile::default()
    };
    store
        .save_video_file(&mut elsewhere, &mut [])
        .await
        .expect("save");

    let show = folder(db.db(), &lib, "Show").await.expect("folder");
    let ids: Vec<&str> = show.files.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, vec![direct.as_str()]);
    let mut folders = show.folders.clone();
    folders.sort();
    assert_eq!(
        folders,
        vec![
            ("Season 1".to_string(), Timestamp(5_000)),
            ("Season 2".to_string(), Timestamp(4_000)),
        ]
    );

    let root = folder(db.db(), &lib, "").await.expect("root");
    let ids: Vec<&str> = root.files.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, vec![top.as_str()]);
    let mut names: Vec<&str> = root.folders.iter().map(|(n, _)| n.as_str()).collect();
    names.sort();
    assert_eq!(names, vec!["Show", "Show 2", "Show%", "Show_"]);

    let season = folder(db.db(), &lib, "Show/Season 1")
        .await
        .expect("season");
    assert_eq!(season.files.len(), 2);
    assert!(season.folders.is_empty());
    assert!(folder(db.db(), &lib, "Sho").await.expect("none").is_empty());
}

/// The range end of a prefix is the prefix with its last character moved
/// up, past the surrogate gap and over the last code point.
#[test]
fn a_prefix_ends_at_its_next_string() {
    assert_eq!(prefix_end(""), None);
    assert_eq!(prefix_end("Show/").as_deref(), Some("Show0"));
    assert_eq!(prefix_end("a\u{D7FF}").as_deref(), Some("a\u{E000}"));
    assert_eq!(prefix_end("a\u{10FFFF}").as_deref(), Some("b"));
    assert_eq!(prefix_end("\u{10FFFF}"), None);
}
