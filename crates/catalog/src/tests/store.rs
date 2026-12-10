//! `internal/catalog`'s store tests, ported one for one.

use super::*;
use moss_platform::timestamp::Timestamp;

// --- helpers from the Go test files ------------------------------------

/// Follows the movie keyset cursor until no rows come back.
async fn collect_pages(store: &Store, mut query: MovieQuery) -> Vec<MovieListing> {
    let mut all = Vec::new();
    for _ in 0..500 {
        let page = store.list_movies_page(&query).await.expect("page");
        if page.is_empty() {
            return all;
        }
        let last = page.last().expect("row");
        query.after = Some(MovieCursor {
            sort_title: last.movie.sort_title.clone(),
            id: last.movie.id.clone(),
        });
        all.extend(page);
    }
    panic!("pagination did not terminate");
}

async fn collect_series_pages(store: &Store, mut query: SeriesQuery) -> Vec<SeriesListing> {
    let mut all = Vec::new();
    for _ in 0..500 {
        let page = store.list_series_page(&query).await.expect("page");
        if page.is_empty() {
            return all;
        }
        let last = page.last().expect("row");
        query.after = Some(SeriesCursor {
            sort_title: last.series.sort_title.clone(),
            id: last.series.id.clone(),
        });
        all.extend(page);
    }
    panic!("pagination did not terminate");
}

// --- store -------------------------------------------------------------

#[tokio::test]
async fn library_round_trip() {
    let (store, _db) = store().await;
    let mut library = Library {
        name: "Films".to_string(),
        kind: KIND_MOVIES.to_string(),
        root_path: "/media/films".to_string(),
        ..Library::default()
    };
    store.create_library(&mut library).await.expect("create");

    let got = store.get_library(&library.id).await.expect("get");
    assert_eq!(got.name, "Films");
    assert_eq!(got.kind, KIND_MOVIES);
    assert_eq!(got.storage_type, "local");
    assert_eq!(got.root_path, "/media/films");
    assert!(
        got.last_scan_at.is_zero(),
        "LastScanAt = {:?}",
        got.last_scan_at
    );

    let at = Timestamp(5_000);
    store.touch_scan(&library.id, at).await.expect("touch");
    assert_eq!(
        store
            .get_library(&library.id)
            .await
            .expect("get")
            .last_scan_at,
        at
    );
    assert_eq!(store.list_libraries().await.expect("list").len(), 1);
    assert!(matches!(
        store.get_library("nope").await,
        Err(Error::NotFound)
    ));

    let mut bad = Library {
        name: "X".to_string(),
        kind: "music".to_string(),
        root_path: "/x".to_string(),
        ..Library::default()
    };
    assert!(
        store.create_library(&mut bad).await.is_err(),
        "created a library with an invalid kind"
    );
}

#[tokio::test]
async fn find_movie() {
    // "Dune" of any year is the older row: the clock must move between the
    // two inserts, or both get the same added_at and the id decides.
    let (store, _db) = clock_store().await;
    let library = library(&store).await;
    let dune = movie(&store, &library, "Dune", 2021).await;
    movie(&store, &library, "Dune", 1984).await;
    let untitled = movie(&store, &library, "Home Video", 0).await;

    let cases = [
        ("Dune", 2021, Some(dune.id.clone())),
        ("dune", 2021, Some(dune.id.clone())),
        ("Home Video", 0, Some(untitled.id.clone())),
        // A year-less folder finds the title of any year.
        ("Dune", 0, Some(dune.id.clone())),
        ("Dune", 1999, None),
        ("Arrival", 2016, None),
    ];
    for (title, year, want) in cases {
        let got = store.find_movie(&library.id, title, year).await;
        match want {
            None => assert!(
                matches!(got, Err(Error::NotFound)),
                "FindMovie({title:?}, {year}) = {got:?}, want ErrNotFound"
            ),
            Some(id) => assert_eq!(got.expect("found").id, id, "FindMovie({title:?}, {year})"),
        }
    }

    let got = store.get_movie(&dune.id).await.expect("get");
    assert_eq!(got.title, "Dune");
    assert_eq!(got.year, 2021);
    assert_eq!(got.match_status, "unmatched");
}

#[test]
fn title_key_ignores_case_and_punctuation() {
    assert_eq!(
        title_key("Magic Repo Man: Dumped by My Party!"),
        title_key("Magic Repo Man - Dumped by My Party!")
    );
    assert_eq!(title_key("Star Wars: Episode IV"), "starwarsepisodeiv");
    assert_eq!(title_key("Amélie"), "amélie");
    assert_eq!(title_key("ÉCOLE 2"), "école2");
    assert_eq!(title_key("進撃の巨人"), "進撃の巨人");
    assert_eq!(title_key("?!"), "");
    assert!(title_matches("?!", "?!"), "the same title matches");
    assert!(!title_matches("?!", "..."), "an empty key names nothing");
}

/// A folder title finds a title whose title or original title differs only
/// in case and punctuation (what the naming engine changes).
#[tokio::test]
async fn find_by_title_key() {
    let (store, _db) = clock_store().await;
    let library = library(&store).await;
    let star = movie(&store, &library, "Star Wars: Episode IV", 1977).await;
    let mut amelie = Movie {
        library_id: library.id.clone(),
        title: "Amelie".into(),
        sort_title: "Amelie".into(),
        original_title: "Le Fabuleux Destin d'Amélie Poulain".into(),
        year: 2001,
        ..Movie::default()
    };
    store.create_movie(&mut amelie).await.expect("movie");
    let repo = series(&store, &library, "Magic Repo Man: Dumped by My Party", 0).await;
    let later = series(&store, &library, "Magic Repo Man - Dumped by My Party", 0).await;

    for (title, year, want) in [
        ("Star Wars - Episode IV", 1977, Some(&star.id)),
        ("star wars episode iv", 0, Some(&star.id)),
        ("Star Wars - Episode IV", 1980, None),
        ("Le Fabuleux Destin dAmélie Poulain", 2001, Some(&amelie.id)),
        ("Star Wars", 1977, None),
    ] {
        let got = store.find_movie(&library.id, title, year).await;
        match want {
            None => assert!(matches!(got, Err(Error::NotFound)), "{title:?}: {got:?}"),
            Some(id) => assert_eq!(&got.expect("found").id, id, "{title:?}"),
        }
    }
    // Several rows with the same key: the oldest, as with the same title.
    assert_eq!(
        store
            .find_series(&library.id, "Magic Repo Man - Dumped by My Party", 0)
            .await
            .expect("series")
            .id,
        repo.id
    );
    assert_ne!(repo.id, later.id);
}

#[tokio::test]
async fn save_video_file() {
    let (store, _db) = store().await;
    let library = library(&store).await;
    let movie = movie(&store, &library, "Dune", 2021).await;

    let mut file = VideoFile {
        owner_kind: OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: "Dune (2021).mkv".to_string(),
        size: 100,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        ..VideoFile::default()
    };
    let mut tracks = vec![
        Track {
            r#type: "video".to_string(),
            number: 1,
            codec: "h264".to_string(),
            width: 1920,
            height: 1080,
            default: true,
            ..Track::default()
        },
        Track {
            r#type: "audio".to_string(),
            number: 1,
            codec: "aac".to_string(),
            language: "eng".to_string(),
            channels: 2,
            ..Track::default()
        },
        Track {
            r#type: "audio".to_string(),
            number: 2,
            codec: "aac".to_string(),
            language: "fra".to_string(),
            channels: 6,
            ..Track::default()
        },
    ];
    store
        .save_video_file(&mut file, &mut tracks)
        .await
        .expect("save");
    assert!(
        !file.id.is_empty() && !file.added_at.is_zero(),
        "insert did not fill id/added_at"
    );

    let saved = store.list_tracks(&file.id).await.expect("tracks");
    assert_eq!(saved.len(), 3);
    assert_eq!(saved[0].r#type, "audio");
    assert_eq!(saved[0].language, "eng");
    assert_eq!(saved[2].width, 1920);
    assert!(saved[2].default);

    // Update replaces the tracks and the version.
    file.version = "v2".to_string();
    file.edition = "4K".to_string();
    file.media_info = r#"{"x":1}"#.to_string();
    file.probed_at = Timestamp(2_000);
    store
        .save_video_file(
            &mut file,
            &mut [Track {
                r#type: "audio".to_string(),
                number: 1,
                codec: "opus".to_string(),
                ..Track::default()
            }],
        )
        .await
        .expect("save again");
    let got = store.get_video_file(&file.id).await.expect("get");
    assert_eq!(got.version, "v2");
    assert_eq!(got.edition, "4K");
    assert_eq!(got.media_info, r#"{"x":1}"#);
    assert_eq!(got.probed_at, Timestamp(2_000));
    let tracks = store.list_tracks(&file.id).await.expect("tracks");
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].codec, "opus");

    let mut ghost = VideoFile {
        id: "nope".to_string(),
        owner_kind: OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: "x.mkv".to_string(),
        ..VideoFile::default()
    };
    assert!(matches!(
        store.save_video_file(&mut ghost, &mut []).await,
        Err(Error::NotFound)
    ));
    let mut duplicate = VideoFile {
        owner_kind: OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: "Dune (2021).mkv".to_string(),
        version: "v".to_string(),
        ..VideoFile::default()
    };
    assert!(
        store
            .save_video_file(&mut duplicate, &mut [])
            .await
            .is_err(),
        "saved a second file with the same path in a library"
    );
}

#[tokio::test]
async fn removed_file_lifecycle() {
    let (store, _db) = store().await;
    let library = library(&store).await;
    let movie = movie(&store, &library, "Dune", 2021).await;
    let file = file(&store, &library, &movie, "Dune (2021).mkv").await;

    store
        .mark_file_removed(&file.id, Timestamp(3_000))
        .await
        .expect("remove");
    let files = store.list_video_files(&library.id).await.expect("files");
    assert_eq!(files.len(), 1, "want the removed file listed");
    assert!(files[0].removed());
    store
        .get_movie(&movie.id)
        .await
        .expect("movie vanished when its only file was removed");

    // The file comes back: saving it with a zero removed_at restores it.
    let mut back = files[0].clone();
    back.removed_at = Timestamp(0);
    store
        .save_video_file(&mut back, &mut [])
        .await
        .expect("restore");
    assert!(store
        .list_movie_files(&movie.id)
        .await
        .expect("files")
        .iter()
        .any(|f| f.id == file.id));

    // The same three questions through the locator vod opens files with
    // (`storage::local`, handoff O13). A second connection cannot see an
    // in-memory database, so this half runs on a file.
    let work = tempfile::tempdir().expect("temp dir");
    let dsn = work.path().join("moss.db").to_string_lossy().into_owned();
    let database = moss_platform::db::open_sqlite(&dsn)
        .await
        .expect("open database");
    database.migrate().await.expect("migrate");
    let located_store = Store::new(database.clone());
    let mut library = crate::Library {
        name: "Films".to_string(),
        kind: crate::KIND_MOVIES.to_string(),
        storage_type: "local".to_string(),
        root_path: "/media/films".to_string(),
        ..crate::Library::default()
    };
    located_store
        .create_library(&mut library)
        .await
        .expect("library");
    let mut movie = crate::Movie {
        library_id: library.id.clone(),
        title: "Dune".to_string(),
        sort_title: "Dune".to_string(),
        year: 2021,
        ..crate::Movie::default()
    };
    located_store.create_movie(&mut movie).await.expect("movie");
    let mut file = crate::VideoFile {
        owner_kind: crate::OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: "Dune (2021).mkv".to_string(),
        version: "v".to_string(),
        ..crate::VideoFile::default()
    };
    located_store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");

    use moss_vodengine::storage::local::{DbLocator, Locator as _};
    let locator = DbLocator::new("sqlite", &dsn).expect("locator");
    let (root, rel) = locator.locate(&file.id).expect("locate");
    assert_eq!(
        (root.as_str(), rel.as_str()),
        ("/media/films", "Dune (2021).mkv")
    );
    let err = locator.locate("nope").expect_err("unknown id");
    assert!(err.is(&moss_vodengine::ERR_NOT_FOUND));

    located_store
        .mark_file_removed(&file.id, Timestamp(3_000))
        .await
        .expect("remove");
    let err = locator.locate(&file.id).expect_err("a removed file");
    assert!(err.is(&moss_vodengine::ERR_NOT_FOUND));
    let mut back = located_store
        .get_video_file(&file.id)
        .await
        .expect("file row");
    back.removed_at = Timestamp(0);
    located_store
        .save_video_file(&mut back, &mut [])
        .await
        .expect("restore");
    locator.locate(&file.id).expect("locate after return");
}

// --- counts ------------------------------------------------------------

#[tokio::test]
async fn library_counts_empty_libraries() {
    let (store, _db) = store().await;
    let movies = library(&store).await;
    let shows = show_library(&store).await;

    let all = store.library_counts().await.expect("counts");
    assert_eq!(all.len(), 2);
    for counts in &all {
        assert_eq!(
            *counts,
            LibraryCounts {
                library_id: counts.library_id.clone(),
                ..LibraryCounts::default()
            }
        );
    }
    for library in [&movies, &shows] {
        assert_eq!(
            store.library_counts_for(&library.id).await.expect("counts"),
            LibraryCounts {
                library_id: library.id.clone(),
                ..LibraryCounts::default()
            }
        );
    }
}

#[tokio::test]
async fn library_counts_per_library() {
    let (store, db) = store().await;
    let films = library(&store).await;
    let other = library_named(&store, "Other", KIND_MOVIES).await;
    let shows = show_library(&store).await;

    // films: three movies, one of each match state, with one probed, one
    // unprobed and one removed file.
    let unmatched = movie(&store, &films, "Unmatched", 2000).await;
    probed_file(&store, &films, &unmatched, "unmatched.mkv").await;
    let mut matched = movie(&store, &films, "Matched", 0).await;
    matched.match_status = MATCH_MATCHED.to_string();
    set_match_status(&db, &matched.id, MATCH_MATCHED).await;
    file(&store, &films, &matched, "matched.mkv").await;
    let manual = movie(&store, &films, "Manual", 0).await;
    set_match_status(&db, &manual.id, MATCH_MANUAL).await;
    let removed = file(&store, &films, &manual, "removed.mkv").await;
    store
        .mark_file_removed(&removed.id, Timestamp(3_000))
        .await
        .expect("remove");

    // other: one matched movie with no file, so nothing may leak from films.
    let solo = movie(&store, &other, "Solo", 0).await;
    set_match_status(&db, &solo.id, MATCH_MATCHED).await;

    // shows: two series (one unmatched, one manual) and three episodes.
    let unmatched_series = series(&store, &shows, "Unmatched Show", 2001).await;
    let unmatched_season = season(&store, &unmatched_series, 1).await;
    episode(&store, &unmatched_season, 1, "One").await;
    episode(&store, &unmatched_season, 2, "Two").await;
    let manual_series = series(&store, &shows, "Manual Show", 2002).await;
    set_series_match_status(&db, &manual_series.id, MATCH_MANUAL).await;
    let manual_season = season(&store, &manual_series, 1).await;
    let ep = episode(&store, &manual_season, 1, "Three").await;
    let ep_file = episode_file(&store, &shows, &ep, "manual-1.mkv").await;
    store
        .mark_file_removed(&ep_file.id, Timestamp(3_000))
        .await
        .expect("remove");
    episode_file(&store, &shows, &ep, "manual-1b.mkv").await;

    let want = [
        (
            films.id.clone(),
            LibraryCounts {
                library_id: films.id.clone(),
                movies: 3,
                files: 2,
                unprobed: 1,
                unmatched: 1,
                size_bytes: 200,
                ..LibraryCounts::default()
            },
        ),
        (
            other.id.clone(),
            LibraryCounts {
                library_id: other.id.clone(),
                movies: 1,
                ..LibraryCounts::default()
            },
        ),
        (
            shows.id.clone(),
            LibraryCounts {
                library_id: shows.id.clone(),
                // Rows without a file are not counted.
                series: 1,
                seasons: 1,
                episodes: 1,
                files: 1,
                unprobed: 1,
                unmatched: 1,
                size_bytes: 100,
                ..LibraryCounts::default()
            },
        ),
    ];
    for (id, expected) in want {
        assert_eq!(
            store.library_counts_for(&id).await.expect("counts"),
            expected,
            "library {id}"
        );
        let all = store.library_counts().await.expect("all counts");
        let found = all
            .into_iter()
            .find(|counts| counts.library_id == id)
            .expect("counts row");
        assert_eq!(found, expected, "library {id} in the whole list");
    }
    assert!(matches!(
        store.library_counts_for("missing").await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn library_counts_no_libraries() {
    let (store, _db) = store().await;
    let got = store.library_counts().await.expect("counts");
    assert!(got.is_empty(), "got {} rows, want 0", got.len());
}

/// `TestLibraryCountsContract`, which ran the counting query on whichever
/// driver `dbtest` selected.
#[tokio::test]
async fn library_counts_contract() {
    let (_store, db) = store().await;
    let store = Store::new(db.db().clone());
    let got = store.library_counts().await.expect("counts");
    assert!(got.is_empty());
}

// --- library update and delete ------------------------------------------

#[tokio::test]
async fn update_library() {
    let (store, _db) = store().await;
    let library = library(&store).await;
    store
        .update_library(
            &library.id,
            &LibraryPatch {
                scan_interval_s: Some(3600),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("interval");

    let got = store
        .update_library(
            &library.id,
            &LibraryPatch {
                name: Some(" Cinema ".to_string()),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("name");
    assert_eq!(got.name, " Cinema ");
    assert_eq!(got.scan_interval_s, 3600);
    assert_eq!(got.root_path, library.root_path);
    assert_eq!(got.kind, library.kind);

    let got = store
        .update_library(
            &library.id,
            &LibraryPatch {
                scan_interval_s: Some(60),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("interval");
    assert_eq!(got.name, " Cinema ");
    assert_eq!(got.scan_interval_s, 60);

    let got = store
        .update_library(
            &library.id,
            &LibraryPatch {
                name: Some("Films".to_string()),
                scan_interval_s: Some(0),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("both");
    assert_eq!((got.name.as_str(), got.scan_interval_s), ("Films", 0));

    let got = store
        .update_library(&library.id, &LibraryPatch::default())
        .await
        .expect("empty patch");
    assert_eq!((got.name.as_str(), got.scan_interval_s), ("Films", 0));
    assert!(matches!(
        store
            .update_library(
                "nope",
                &LibraryPatch {
                    name: Some("Films".to_string()),
                    ..LibraryPatch::default()
                }
            )
            .await,
        Err(Error::NotFound)
    ));

    let stored = store.get_library(&library.id).await.expect("stored");
    assert_eq!((stored.name.as_str(), stored.scan_interval_s), ("Films", 0));
}

#[tokio::test]
async fn automatic_lookup_switch() {
    let (store, _db) = store().await;
    let library = library(&store).await;
    assert!(
        store
            .get_library(&library.id)
            .await
            .expect("get")
            .auto_metadata,
        "new library: AutoMetadata on"
    );
    let got = store
        .update_library(
            &library.id,
            &LibraryPatch {
                auto_metadata: Some(false),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("off");
    assert!(!got.auto_metadata);
    let got = store
        .update_library(
            &library.id,
            &LibraryPatch {
                name: Some("Renamed".to_string()),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("rename");
    assert!(!got.auto_metadata, "a rename changed the switch");
    let all = store.list_libraries().await.expect("list");
    assert_eq!(all.len(), 1);
    assert!(!all[0].auto_metadata);
    let got = store
        .update_library(
            &library.id,
            &LibraryPatch {
                auto_metadata: Some(true),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("on");
    assert!(got.auto_metadata);
}

#[tokio::test]
async fn delete_library() {
    let (store, db) = store().await;
    let mut populated = Vec::new();
    for name in ["Doomed", "Kept"] {
        let library = library_named(&store, name, KIND_MOVIES).await;
        let mut movies = Vec::new();
        let mut files = Vec::new();
        for i in 0..2 {
            let movie = movie(
                &store,
                &library,
                &format!("{name} {}", (b'A' as usize + i as usize) as u8 as char),
                2000 + i as i64,
            )
            .await;
            insert_external_id(&db, OWNER_MOVIE, &movie.id, "tmdb", &movie.id).await;
            insert_movie_provider_data(&db, &movie.id, "tmdb", 1, "{}").await;
            insert_image(
                &db,
                OWNER_MOVIE,
                &movie.id,
                IMAGE_POSTER,
                &format!("{name}/poster-{}.jpg", movie.id),
            )
            .await;
            insert_watch_progress(&db, OWNER_MOVIE, &movie.id).await;
            let mut file = file_of(
                &store,
                OWNER_MOVIE,
                &movie.id,
                &library,
                &format!("{name}-{}.mkv", movie.id),
                false,
            )
            .await;
            store
                .save_video_file(
                    &mut file,
                    &mut [Track {
                        r#type: "audio".to_string(),
                        number: 1,
                        codec: "aac".to_string(),
                        ..Track::default()
                    }],
                )
                .await
                .expect("track");
            movies.push(movie);
            files.push(file);
        }
        populated.push((library, movies, files));
    }
    let (doomed, doomed_movies, doomed_files) = &populated[0];
    let (kept, kept_movies, _) = &populated[1];

    let deleted = store.delete_library(&doomed.id).await.expect("delete");
    let mut want_files = vec![doomed_files[0].id.clone(), doomed_files[1].id.clone()];
    want_files.sort();
    let mut got_files = deleted.file_ids.clone();
    got_files.sort();
    assert_eq!(got_files, want_files);
    assert_eq!(deleted.image_paths.len(), 2, "want the two image paths");

    assert!(matches!(
        store.get_library(&doomed.id).await,
        Err(Error::NotFound)
    ));
    for (table, want) in [("movies", 0), ("video_files", 0)] {
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) AS n FROM {table} WHERE library_id = ?"),
                &[doomed.id.clone().into()],
            )
            .await,
            want,
            "{table} of the deleted library"
        );
    }
    for movie in doomed_movies {
        for (table, column) in [
            ("external_ids", "owner_id"),
            ("images", "owner_id"),
            ("movie_provider_data", "movie_id"),
            ("watch_progress", "owner_id"),
        ] {
            assert_eq!(
                count(
                    &db,
                    &format!("SELECT COUNT(*) AS n FROM {table} WHERE {column} = ?"),
                    &[movie.id.clone().into()],
                )
                .await,
                0,
                "{table} of the deleted movie"
            );
        }
    }
    assert_eq!(
        count(&db, "SELECT COUNT(*) AS n FROM tracks", &[]).await,
        2,
        "the second library's tracks"
    );

    // The other library and everything below it is untouched.
    store.get_library(&kept.id).await.expect("kept library");
    for movie in kept_movies {
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) AS n FROM movies WHERE library_id = ?",
                &[kept.id.clone().into()],
            )
            .await,
            2
        );
        for (table, column) in [
            ("external_ids", "owner_id"),
            ("images", "owner_id"),
            ("movie_provider_data", "movie_id"),
            ("watch_progress", "owner_id"),
        ] {
            assert_eq!(
                count(
                    &db,
                    &format!("SELECT COUNT(*) AS n FROM {table} WHERE {column} = ?"),
                    &[movie.id.clone().into()],
                )
                .await,
                1,
                "{table} of the kept movie"
            );
        }
    }

    // An unknown library changes nothing.
    assert!(matches!(
        store.delete_library("nope").await,
        Err(Error::NotFound)
    ));
    assert_eq!(
        count(&db, "SELECT COUNT(*) AS n FROM libraries", &[]).await,
        1
    );
    assert_eq!(count(&db, "SELECT COUNT(*) AS n FROM movies", &[]).await, 2);
    assert_eq!(
        count(&db, "SELECT COUNT(*) AS n FROM video_files", &[]).await,
        2
    );
}

#[tokio::test]
async fn delete_library_shows() {
    let (store, db) = store().await;
    let mut populated = Vec::new();
    for (name, root) in [
        ("Doomed", "/media/doomed-shows"),
        ("Kept", "/media/kept-shows"),
    ] {
        let mut library = Library {
            name: name.to_string(),
            kind: KIND_SHOWS.to_string(),
            root_path: root.to_string(),
            ..Library::default()
        };
        store.create_library(&mut library).await.expect("library");
        let series = series(&store, &library, name, 2000).await;
        let season = season(&store, &series, 1).await;
        let episode = episode(&store, &season, 1, "Pilot").await;
        for (kind, id) in [
            (OWNER_SERIES, series.id.clone()),
            (OWNER_SEASON, season.id.clone()),
            (OWNER_EPISODE, episode.id.clone()),
        ] {
            insert_external_id(&db, kind, &id, "tmdb", &id).await;
            insert_image(&db, kind, &id, IMAGE_POSTER, &format!("{name}/{id}.jpg")).await;
        }
        insert_watch_progress(&db, OWNER_EPISODE, &episode.id).await;
        populated.push((library, series, season, episode));
    }
    let (doomed, doomed_series, doomed_season, doomed_episode) = &populated[0];
    let (kept, kept_series, kept_season, kept_episode) = &populated[1];

    let deleted = store.delete_library(&doomed.id).await.expect("delete");
    let mut want_paths = vec![
        format!("Doomed/{}.jpg", doomed_series.id),
        format!("Doomed/{}.jpg", doomed_season.id),
        format!("Doomed/{}.jpg", doomed_episode.id),
    ];
    want_paths.sort();
    let mut got_paths = deleted.image_paths.clone();
    got_paths.sort();
    assert_eq!(got_paths, want_paths);

    for (table, id) in [
        ("series", &doomed_series.id),
        ("seasons", &doomed_season.id),
        ("episodes", &doomed_episode.id),
    ] {
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) AS n FROM {table} WHERE id = ?"),
                &[id.clone().into()],
            )
            .await,
            0,
            "{table} of the deleted library"
        );
    }
    for (kind, id) in [
        (OWNER_SERIES, &doomed_series.id),
        (OWNER_SEASON, &doomed_season.id),
        (OWNER_EPISODE, &doomed_episode.id),
    ] {
        for table in ["external_ids", "images"] {
            assert_eq!(
                count(
                    &db,
                    &format!(
                        "SELECT COUNT(*) AS n FROM {table} WHERE owner_kind = ? AND owner_id = ?"
                    ),
                    &[kind.into(), id.clone().into()],
                )
                .await,
                0,
                "{table} of the deleted {kind}"
            );
        }
    }
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) AS n FROM watch_progress WHERE owner_kind = ? AND owner_id = ?",
            &[OWNER_EPISODE.into(), doomed_episode.id.clone().into()],
        )
        .await,
        0
    );

    // The other library and everything below it is untouched.
    store.get_library(&kept.id).await.expect("kept library");
    store
        .get_series(&kept_series.id)
        .await
        .expect("kept series");
    store
        .get_season(&kept_season.id)
        .await
        .expect("kept season");
    store
        .get_episode(&kept_episode.id)
        .await
        .expect("kept episode");
    for (kind, id) in [
        (OWNER_SERIES, &kept_series.id),
        (OWNER_SEASON, &kept_season.id),
        (OWNER_EPISODE, &kept_episode.id),
    ] {
        for table in ["external_ids", "images"] {
            assert_eq!(
                count(
                    &db,
                    &format!(
                        "SELECT COUNT(*) AS n FROM {table} WHERE owner_kind = ? AND owner_id = ?"
                    ),
                    &[kind.into(), id.clone().into()],
                )
                .await,
                1,
                "{table} of the kept {kind}"
            );
        }
    }
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) AS n FROM watch_progress WHERE owner_kind = ? AND owner_id = ?",
            &[OWNER_EPISODE.into(), kept_episode.id.clone().into()],
        )
        .await,
        1
    );
}

// --- shortcuts ---------------------------------------------------------

#[tokio::test]
async fn shortcuts_belong_to_their_user() {
    let (store, db) = store().await;
    for id in ["u1", "u2"] {
        db.query(
            "INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES (?, ?, ?, 1, 1)",
        )
        .bind(id)
        .bind(id)
        .bind(id)
        .execute(db.db())
        .await
        .expect("user");
    }

    let mut later = Shortcut {
        user_id: "u1".to_string(),
        name: "Later".to_string(),
        filter: r#"{"kind":"movie"}"#.to_string(),
        position: 2,
        ..Shortcut::default()
    };
    let mut first = Shortcut {
        user_id: "u1".to_string(),
        name: "Anime".to_string(),
        filter: r#"{"genre":"Anime"}"#.to_string(),
        pinned: true,
        position: 1,
        ..Shortcut::default()
    };
    let mut theirs = Shortcut {
        user_id: "u2".to_string(),
        name: "Theirs".to_string(),
        filter: "{}".to_string(),
        ..Shortcut::default()
    };
    for shortcut in [&mut later, &mut first, &mut theirs] {
        store.create_shortcut(shortcut).await.expect("create");
    }

    let list = store.list_shortcuts("u1").await.expect("list");
    assert_eq!(
        list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        vec!["Anime", "Later"],
        "position order without u2's shortcut"
    );
    assert!(matches!(
        store.get_shortcut("u2", &first.id).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.delete_shortcut("u2", &first.id).await,
        Err(Error::NotFound)
    ));

    let mut got = store.get_shortcut("u1", &first.id).await.expect("get");
    got.name = "Anime shows".to_string();
    got.pinned = false;
    got.position = 5;
    got.filter = r#"{"kind":"series"}"#.to_string();
    store.save_shortcut(&mut got).await.expect("save");
    let again = store.get_shortcut("u1", &first.id).await.expect("again");
    assert_eq!(again.name, "Anime shows");
    assert!(!again.pinned);
    assert_eq!(again.position, 5);
    assert_eq!(again.filter, r#"{"kind":"series"}"#);

    store
        .delete_shortcut("u1", &first.id)
        .await
        .expect("delete");
    assert!(matches!(
        store.get_shortcut("u1", &first.id).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.save_shortcut(&mut got).await,
        Err(Error::NotFound)
    ));
}

// --- collections -------------------------------------------------------

#[tokio::test]
async fn collection_from_provider_shares_one_row_per_library() {
    let (store, db) = store().await;
    let library = library(&store).await;
    let first = movie(&store, &library, "Batman Begins", 2005).await;
    let second = movie(&store, &library, "The Dark Knight", 2008).await;
    insert_collection(&db, "c263", &library.id, "263", "Batman Collection", "").await;
    for movie in [&first, &second] {
        link_collection(&db, &movie.id, "c263").await;
    }

    let got = store.get_movie(&first.id).await.expect("get");
    assert_eq!(got.collection_id, "c263");
    assert_eq!(got.collection_name, "Batman Collection");
    let again = store.get_movie(&second.id).await.expect("get");
    assert_eq!(again.collection_id, got.collection_id);
    let collection = store
        .collection_by_id(&got.collection_id)
        .await
        .expect("collection");
    assert_eq!(collection.name, "Batman Collection");
    assert_eq!(collection.item_count, 2);
    assert_eq!(collection.library_id, library.id);
    assert_eq!(collection.provider, "tmdb");
}

#[tokio::test]
async fn collection_members_in_release_order() {
    let (store, db) = store().await;
    let library = library(&store).await;
    let late = movie(&store, &library, "Late", 2010).await;
    let early = movie(&store, &library, "Early", 1999).await;
    insert_collection(&db, "c1", &library.id, "1", "Series", "").await;
    for movie in [&late, &early] {
        link_collection(&db, &movie.id, "c1").await;
    }
    set_movie_fields(&db, &late.id, "2010-01-01", None, &[], true).await;
    set_movie_fields(&db, &early.id, "1999-06-01", None, &[], true).await;

    let page = store
        .collections_page(&library.id, 1, "", "", 10)
        .await
        .expect("page");
    assert_eq!(page.len(), 1);
    let members = store
        .collection_members(&page[0].id)
        .await
        .expect("members");
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].id, early.id, "early then late");
    assert_eq!(members[1].id, late.id);
}

#[tokio::test]
async fn collections_page_min_items_and_cursor() {
    let (store, db) = store().await;
    let library = library(&store).await;
    // Alpha and Beta have two movies each; Solo has one.
    let mut names = Vec::new();
    for (i, name) in ["Alpha", "Alpha", "Beta", "Beta", "Solo"]
        .iter()
        .enumerate()
    {
        let movie = movie(&store, &library, name, 2000 + i as i64).await;
        let id = format!("col-{name}");
        if !names.contains(&name.to_string()) {
            names.push(name.to_string());
            insert_collection(&db, &id, &library.id, name, name, "").await;
        }
        link_collection(&db, &movie.id, &id).await;
    }

    let all = store
        .collections_page(&library.id, 2, "", "", 10)
        .await
        .expect("min 2");
    assert_eq!(
        all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        vec!["Alpha", "Beta"]
    );
    let one = store
        .collections_page(&library.id, 1, "", "", 10)
        .await
        .expect("min 1");
    assert_eq!(one.len(), 3);

    let first = store
        .collections_page(&library.id, 1, "", "", 1)
        .await
        .expect("first");
    let next = store
        .collections_page(&library.id, 1, &first[0].name, &first[0].id, 1)
        .await
        .expect("next");
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].name, "Beta");

    assert!(matches!(
        store.collection_by_id("ghost").await,
        Err(Error::NotFound)
    ));
}

// --- movies ------------------------------------------------------------

#[tokio::test]
async fn list_movies_page_walks_every_movie_once() {
    let (store, _db) = store().await;
    let library = library(&store).await;

    let mut want: Vec<(String, String)> = Vec::new();
    // Duplicate sort titles exercise id tie-breaking; quotes and non-ASCII
    // exercise cursor round-tripping.
    let mut titles: Vec<&str> = vec![r#"Le "Fabuleux" Destin d'Amélie"#; 6];
    titles.extend_from_slice(&[
        "Alien",
        "Arrival",
        "Brazil",
        "Dune",
        "Heat",
        "Up",
        "Zodiac",
        "Æon Flux",
    ]);
    for title in titles {
        let movie = movie(&store, &library, title, 0).await;
        file(&store, &library, &movie, &format!("{}.mkv", movie.id)).await;
    }
    let all = store
        .list_movies_page(&MovieQuery {
            library_id: library.id.clone(),
            limit: 100,
            ..MovieQuery::default()
        })
        .await
        .expect("all");
    for listing in &all {
        want.push((listing.movie.sort_title.clone(), listing.movie.id.clone()));
    }
    want.sort();

    for limit in [1, 3, 4, 100] {
        let got = collect_pages(
            &store,
            MovieQuery {
                library_id: library.id.clone(),
                limit,
                ..MovieQuery::default()
            },
        )
        .await;
        assert_eq!(got.len(), want.len(), "limit {limit}: every movie once");
        let mut seen = std::collections::HashSet::new();
        for (i, listing) in got.iter().enumerate() {
            assert!(
                seen.insert(listing.movie.id.clone()),
                "limit {limit}: movie {} returned twice",
                listing.movie.id
            );
            assert_eq!(
                (listing.movie.sort_title.clone(), listing.movie.id.clone()),
                want[i],
                "limit {limit}: position {i}"
            );
        }
    }

    // A page is capped by limit, and a cursor past the end returns nothing.
    let page = store
        .list_movies_page(&MovieQuery {
            library_id: library.id.clone(),
            limit: 3,
            ..MovieQuery::default()
        })
        .await
        .expect("first page");
    assert_eq!(page.len(), 3);
    let last = want.last().expect("last");
    let past = store
        .list_movies_page(&MovieQuery {
            library_id: library.id.clone(),
            after: Some(MovieCursor {
                sort_title: last.0.clone(),
                id: last.1.clone(),
            }),
            limit: 3,
            ..MovieQuery::default()
        })
        .await
        .expect("past");
    assert!(past.is_empty(), "cursor past the end");
    for limit in [0, -1] {
        let page = store
            .list_movies_page(&MovieQuery {
                library_id: library.id.clone(),
                limit,
                ..MovieQuery::default()
            })
            .await
            .expect("limit");
        assert!(page.is_empty(), "limit {limit}");
    }
}

#[tokio::test]
async fn list_movies_page_search() {
    let (store, _db) = store().await;
    let library = library(&store).await;
    for title in [
        "The Dark Knight",
        "dark City",
        "100% Wolf",
        "1000 Places",
        "foo_bar",
        "fooXbar",
        r"back\slash",
        "100%",
    ] {
        let movie = movie(&store, &library, title, 0).await;
        file(&store, &library, &movie, &format!("{}.mkv", movie.id)).await;
    }

    let cases: [(&str, Vec<&str>); 7] = [
        ("dark", vec!["The Dark Knight", "dark City"]),
        ("DARK", vec!["The Dark Knight", "dark City"]),
        ("100%", vec!["100% Wolf", "100%"]),
        ("foo_bar", vec!["foo_bar"]),
        (r"\", vec![r"back\slash"]),
        ("slash", vec![r"back\slash"]),
        ("nothing", vec![]),
    ];
    for (search, want) in cases {
        let got = collect_pages(
            &store,
            MovieQuery {
                library_id: library.id.clone(),
                search: search.to_string(),
                limit: 2,
                ..MovieQuery::default()
            },
        )
        .await;
        let mut got: Vec<String> = got.into_iter().map(|l| l.movie.title).collect();
        got.sort();
        let mut want: Vec<String> = want.into_iter().map(str::to_string).collect();
        want.sort();
        assert_eq!(got, want, "search {search:?}");
    }
}

#[tokio::test]
async fn list_movies_page_skips_movies_without_live_files() {
    let (store, _db) = store().await;
    let library = library(&store).await;

    let visible = movie(&store, &library, "Visible", 0).await;
    file(&store, &library, &visible, "visible.mkv").await;
    movie(&store, &library, "No Files", 0).await;

    let gone = movie(&store, &library, "Gone", 0).await;
    let gone_file = file(&store, &library, &gone, "gone.mkv").await;
    store
        .mark_file_removed(&gone_file.id, Timestamp(3_000))
        .await
        .expect("remove");

    let mixed = movie(&store, &library, "Mixed", 0).await;
    let old = file(&store, &library, &mixed, "mixed-old.mkv").await;
    file(&store, &library, &mixed, "mixed-new.mkv").await;
    store
        .mark_file_removed(&old.id, Timestamp(3_000))
        .await
        .expect("remove");

    let other = library_named(&store, "Other", KIND_MOVIES).await;
    let foreign = movie(&store, &other, "Foreign", 0).await;
    file(&store, &other, &foreign, "foreign.mkv").await;

    let got = collect_pages(
        &store,
        MovieQuery {
            library_id: library.id.clone(),
            limit: 1,
            ..MovieQuery::default()
        },
    )
    .await;
    let mut ids: Vec<String> = got.into_iter().map(|l| l.movie.id).collect();
    ids.sort();
    let mut want = vec![visible.id, mixed.id];
    want.sort();
    assert_eq!(ids, want);
}

#[tokio::test]
async fn list_movies_page_playable_and_poster() {
    let (store, db) = store().await;
    let library = library(&store).await;

    let unprobed = movie(&store, &library, "Unprobed", 0).await;
    file(&store, &library, &unprobed, "unprobed.mkv").await;

    let probed = movie(&store, &library, "Probed", 0).await;
    probed_file(&store, &library, &probed, "probed.mkv").await;

    let poster = movie(&store, &library, "Poster", 0).await;
    file(&store, &library, &poster, "poster.mkv").await;
    insert_image(
        &db,
        OWNER_MOVIE,
        &poster.id,
        IMAGE_POSTER,
        "images/poster.jpg",
    )
    .await;

    let backdrop_only = movie(&store, &library, "Backdrop Only", 0).await;
    file(&store, &library, &backdrop_only, "backdrop.mkv").await;
    insert_image(
        &db,
        OWNER_MOVIE,
        &backdrop_only.id,
        IMAGE_BACKDROP,
        "images/backdrop.jpg",
    )
    .await;

    let probe_removed = movie(&store, &library, "Probe Removed", 0).await;
    let dead = probed_file(&store, &library, &probe_removed, "dead.mkv").await;
    file(&store, &library, &probe_removed, "live.mkv").await;
    store
        .mark_file_removed(&dead.id, Timestamp(4_000))
        .await
        .expect("remove");

    let got: std::collections::HashMap<String, MovieListing> = collect_pages(
        &store,
        MovieQuery {
            library_id: library.id.clone(),
            limit: 2,
            ..MovieQuery::default()
        },
    )
    .await
    .into_iter()
    .map(|listing| (listing.movie.title.clone(), listing))
    .collect();
    for (title, playable, has_poster) in [
        ("Unprobed", false, false),
        ("Probed", true, false),
        ("Poster", false, true),
        ("Backdrop Only", false, false),
        ("Probe Removed", false, false),
    ] {
        let listing = got
            .get(title)
            .unwrap_or_else(|| panic!("movie {title:?} missing"));
        assert_eq!(
            (listing.playable, listing.has_poster),
            (playable, has_poster),
            "{title:?}"
        );
    }
}

#[tokio::test]
async fn list_movie_files() {
    let (store, _db) = store().await;
    let library = library(&store).await;
    let film = movie(&store, &library, "Dune", 2021).await;

    assert!(store
        .list_movie_files(&film.id)
        .await
        .expect("empty")
        .is_empty());
    file(&store, &library, &film, "b.mkv").await;
    file(&store, &library, &film, "a.mkv").await;
    let removed = file(&store, &library, &film, "c.mkv").await;
    let other = movie(&store, &library, "Other", 0).await;
    file(&store, &library, &other, "other.mkv").await;
    store
        .mark_file_removed(&removed.id, Timestamp(3_000))
        .await
        .expect("remove");

    let files = store.list_movie_files(&film.id).await.expect("files");
    let rels: Vec<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
    assert_eq!(rels, vec!["a.mkv", "b.mkv"]);
    let other_files = store.list_movie_files(&other.id).await.expect("other");
    assert_eq!(other_files.len(), 1);
    assert_eq!(other_files[0].rel_path, "other.mkv");
}

#[tokio::test]
async fn list_movies() {
    let (store, _db) = store().await;
    let library = library(&store).await;
    let other = library_named(&store, "Other", KIND_MOVIES).await;
    assert!(store
        .list_movies(&library.id)
        .await
        .expect("empty")
        .is_empty());
    for title in ["b", "c", "a"] {
        movie(&store, &library, title, 0).await;
    }
    // A second movie with sort title "b" but an id that sorts last: ties are
    // ordered by id.
    let mut twin = Movie {
        id: "zzz".to_string(),
        library_id: library.id.clone(),
        title: "B2".to_string(),
        sort_title: "b".to_string(),
        ..Movie::default()
    };
    store.create_movie(&mut twin).await.expect("twin");
    movie(&store, &other, "x", 0).await;

    let got = store.list_movies(&library.id).await.expect("list");
    assert_eq!(got.len(), 4);
    assert_eq!(
        got.iter()
            .map(|m| m.sort_title.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b", "b", "c"]
    );
    assert!(got[1].id < got[2].id, "ties not ordered by id");
}

#[tokio::test]
async fn create_movie_stores_metadata_fields() {
    let (store, _db) = store().await;
    let library = library(&store).await;
    let mut movie = Movie {
        library_id: library.id.clone(),
        title: "T".to_string(),
        sort_title: "t".to_string(),
        overview: "o".to_string(),
        adult: true,
        genres: vec!["a".to_string()],
        locked_fields: vec!["title".to_string()],
        ratings: "[]".to_string(),
        ..Movie::default()
    };
    store.create_movie(&mut movie).await.expect("create");
    let got = store.get_movie(&movie.id).await.expect("get");
    assert_eq!(got.overview, "o");
    assert!(got.adult);
    assert_eq!(got.genres, vec!["a".to_string()]);
    assert_eq!(got.locked_fields, vec!["title".to_string()]);
    assert_eq!(got.ratings, "[]");
}

// --- shows -------------------------------------------------------------

#[tokio::test]
async fn series_round_trip() {
    let (store, _db) = store().await;
    let library = show_library(&store).await;

    let mut series = Series {
        library_id: library.id.clone(),
        title: "The Wire".to_string(),
        sort_title: "wire".to_string(),
        year: 2002,
        original_title: "The Wire".to_string(),
        original_language: "en".to_string(),
        first_air_date: "2002-06-02".to_string(),
        status: "Ended".to_string(),
        overview: "Baltimore.".to_string(),
        tagline: "Listen carefully.".to_string(),
        homepage: "https://example.com".to_string(),
        content_rating: "TV-MA".to_string(),
        adult: false,
        ratings: r#"[{"source":"tmdb","value":8.6}]"#.to_string(),
        genres: vec!["Drama".to_string()],
        keywords: vec!["police".to_string()],
        networks: vec!["HBO".to_string()],
        locked_fields: vec!["title".to_string()],
        ..Series::default()
    };
    store.create_series(&mut series).await.expect("create");
    assert!(!series.id.is_empty() && !series.added_at.is_zero());
    assert_eq!(series.match_status, MATCH_UNMATCHED);

    let got = store.get_series(&series.id).await.expect("get");
    assert_eq!(got.title, "The Wire");
    assert_eq!(got.sort_title, "wire");
    assert_eq!(got.year, 2002);
    assert_eq!(got.first_air_date, "2002-06-02");
    assert_eq!(got.genres, vec!["Drama".to_string()]);
    assert_eq!(got.networks, vec!["HBO".to_string()]);
    assert_eq!(got.locked_fields, vec!["title".to_string()]);
    assert_eq!(got.ratings, r#"[{"source":"tmdb","value":8.6}]"#);
    assert!(matches!(
        store.get_series("nope").await,
        Err(Error::NotFound)
    ));

    // FindSeries is case-insensitive and distinguishes an unknown year.
    let other = super::series(&store, &library, "The Wire", 0).await;
    assert_eq!(
        store
            .find_series(&library.id, "the wire", 0)
            .await
            .expect("no year")
            .id,
        other.id
    );
    assert_eq!(
        store
            .find_series(&library.id, "THE WIRE", 2002)
            .await
            .expect("year")
            .id,
        series.id
    );
    assert!(matches!(
        store.find_series(&library.id, "The Wire", 1999).await,
        Err(Error::NotFound)
    ));
    assert_eq!(store.list_series(&library.id).await.expect("list").len(), 2);

    // A folder with no year finds a series of any year, a year-less one first.
    let dated = super::series(&store, &library, "Show", 2020).await;
    assert_eq!(
        store
            .find_series(&library.id, "show", 0)
            .await
            .expect("any year")
            .id,
        dated.id
    );
    let undated = super::series(&store, &library, "Show", 0).await;
    assert_eq!(
        store
            .find_series(&library.id, "show", 0)
            .await
            .expect("no year first")
            .id,
        undated.id
    );
}

#[tokio::test]
async fn list_series_page_walks_every_series_once() {
    let (store, _db) = store().await;
    let library = show_library(&store).await;

    let mut want: Vec<(String, String)> = Vec::new();
    let mut titles: Vec<&str> = vec![r#"Le "Fabuleux" Destin d'Amélie"#; 6];
    titles.extend_from_slice(&[
        "Alien",
        "Arrival",
        "Brazil",
        "Dune",
        "Heat",
        "Up",
        "Zodiac",
        "Æon Flux",
    ]);
    for title in titles {
        let series = playable_series(&store, &library, title).await;
        want.push((series.sort_title, series.id));
    }
    want.sort();

    for limit in [1, 3, 4, 100] {
        let got = collect_series_pages(
            &store,
            SeriesQuery {
                library_id: library.id.clone(),
                limit,
                ..SeriesQuery::default()
            },
        )
        .await;
        assert_eq!(got.len(), want.len(), "limit {limit}: every series once");
        let mut seen = std::collections::HashSet::new();
        for (i, listing) in got.iter().enumerate() {
            assert!(
                seen.insert(listing.series.id.clone()),
                "limit {limit}: series {} returned twice",
                listing.series.id
            );
            assert_eq!(
                (listing.series.sort_title.clone(), listing.series.id.clone()),
                want[i],
                "limit {limit}: position {i}"
            );
        }
    }

    let page = store
        .list_series_page(&SeriesQuery {
            library_id: library.id.clone(),
            limit: 3,
            ..SeriesQuery::default()
        })
        .await
        .expect("first page");
    assert_eq!(page.len(), 3);
    let last = want.last().expect("last");
    let past = store
        .list_series_page(&SeriesQuery {
            library_id: library.id.clone(),
            after: Some(SeriesCursor {
                sort_title: last.0.clone(),
                id: last.1.clone(),
            }),
            limit: 3,
            ..SeriesQuery::default()
        })
        .await
        .expect("past");
    assert!(past.is_empty(), "cursor past the end");
    for limit in [0, -1] {
        let page = store
            .list_series_page(&SeriesQuery {
                library_id: library.id.clone(),
                limit,
                ..SeriesQuery::default()
            })
            .await
            .expect("limit");
        assert!(page.is_empty(), "limit {limit}");
    }
}

#[tokio::test]
async fn list_series_page_filters() {
    let (store, db) = store().await;
    let library = show_library(&store).await;

    let visible = series(&store, &library, "Visible", 0).await;
    let visible_season = season(&store, &visible, 1).await;
    let visible_episode = episode(&store, &visible_season, 1, "Pilot").await;
    episode_file(&store, &library, &visible_episode, "visible.mkv").await;

    series(&store, &library, "No Files", 0).await;

    let gone = series(&store, &library, "Gone", 0).await;
    let gone_season = season(&store, &gone, 1).await;
    let gone_episode = episode(&store, &gone_season, 1, "Pilot").await;
    let gone_file = episode_file(&store, &library, &gone_episode, "gone.mkv").await;
    store
        .mark_file_removed(&gone_file.id, Timestamp(3_000))
        .await
        .expect("remove");

    let mixed = series(&store, &library, "Mixed", 0).await;
    let mixed_season = season(&store, &mixed, 1).await;
    let mixed_episode = episode(&store, &mixed_season, 1, "Pilot").await;
    let old = episode_file(&store, &library, &mixed_episode, "mixed-old.mkv").await;
    episode_file(&store, &library, &mixed_episode, "mixed-new.mkv").await;
    store
        .mark_file_removed(&old.id, Timestamp(3_000))
        .await
        .expect("remove");

    let probed = series(&store, &library, "Probed", 0).await;
    let probed_season = season(&store, &probed, 1).await;
    let probed_episode = episode(&store, &probed_season, 1, "Pilot").await;
    file_of(
        &store,
        OWNER_EPISODE,
        &probed_episode.id,
        &library,
        "probed.mkv",
        true,
    )
    .await;

    let poster = series(&store, &library, "Poster", 0).await;
    let poster_season = season(&store, &poster, 1).await;
    let poster_episode = episode(&store, &poster_season, 1, "Pilot").await;
    episode_file(&store, &library, &poster_episode, "poster.mkv").await;
    insert_image(
        &db,
        OWNER_SERIES,
        &poster.id,
        IMAGE_POSTER,
        "images/poster.jpg",
    )
    .await;

    let other = library_named(&store, "Other", KIND_SHOWS).await;
    let foreign = series(&store, &other, "Foreign", 0).await;
    let foreign_season = season(&store, &foreign, 1).await;
    let foreign_episode = episode(&store, &foreign_season, 1, "Pilot").await;
    episode_file(&store, &other, &foreign_episode, "foreign.mkv").await;

    let got: std::collections::HashMap<String, SeriesListing> = collect_series_pages(
        &store,
        SeriesQuery {
            library_id: library.id.clone(),
            limit: 2,
            ..SeriesQuery::default()
        },
    )
    .await
    .into_iter()
    .map(|listing| (listing.series.title.clone(), listing))
    .collect();
    for (title, playable, has_poster) in [
        ("Visible", false, false),
        ("Mixed", false, false),
        ("Probed", true, false),
        ("Poster", false, true),
    ] {
        let listing = got
            .get(title)
            .unwrap_or_else(|| panic!("series {title:?} missing"));
        assert_eq!(
            (listing.playable, listing.has_poster),
            (playable, has_poster),
            "{title:?}"
        );
    }
    assert_eq!(got.len(), 4, "want exactly the four live series: {got:?}");
    for title in ["No Files", "Gone"] {
        assert!(!got.contains_key(title), "series {title:?} is listed");
    }
    assert!(!got.contains_key("Foreign"), "series from another library");

    let search = collect_series_pages(
        &store,
        SeriesQuery {
            library_id: library.id.clone(),
            search: "pro".to_string(),
            limit: 10,
            ..SeriesQuery::default()
        },
    )
    .await;
    assert_eq!(search.len(), 1);
    assert_eq!(search[0].series.title, "Probed");
}

#[tokio::test]
async fn seasons_and_episodes() {
    let (store, _db) = store().await;
    let library = show_library(&store).await;
    let series = series(&store, &library, "The Wire", 2002).await;

    let second = season(&store, &series, 2).await;
    let first = season(&store, &series, 1).await;
    assert!(
        !second.id.is_empty() && !second.added_at.is_zero(),
        "defaults"
    );
    let mut duplicate = Season {
        series_id: series.id.clone(),
        number: 1,
        ..Season::default()
    };
    assert!(
        store.create_season(&mut duplicate).await.is_err(),
        "created two seasons with the same number"
    );

    let seasons = store.list_seasons(&series.id).await.expect("seasons");
    assert_eq!(
        seasons.iter().map(|s| s.number).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(store.get_season(&first.id).await.expect("get").number, 1);
    assert_eq!(
        store.find_season(&series.id, 2).await.expect("find").id,
        second.id
    );
    assert!(matches!(
        store.find_season(&series.id, 9).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.get_season("nope").await,
        Err(Error::NotFound)
    ));

    // Episodes may arrive out of order; absolute numbers and the provider
    // fields round-trip, and an empty absolute number reads back as 0.
    episode(&store, &first, 2, "The Detail").await;
    let mut episode = Episode {
        season_id: first.id.clone(),
        series_id: series.id.clone(),
        number: 1,
        absolute_number: 11,
        title: "The Target".to_string(),
        overview: "Pilot.".to_string(),
        air_date: "2002-06-02".to_string(),
        runtime_s: 3540,
        locked_fields: vec!["title".to_string()],
        ..Episode::default()
    };
    store.save_episode(&mut episode).await.expect("save");
    assert!(!episode.id.is_empty() && !episode.added_at.is_zero());
    assert_eq!(episode.match_status, MATCH_UNMATCHED);
    let mut duplicate = Episode {
        season_id: first.id.clone(),
        series_id: series.id.clone(),
        number: 1,
        title: "Dup".to_string(),
        ..Episode::default()
    };
    assert!(
        store.save_episode(&mut duplicate).await.is_err(),
        "created two episodes with the same number in a season"
    );

    let got = store.get_episode(&episode.id).await.expect("get");
    assert_eq!(got.title, "The Target");
    assert_eq!(got.absolute_number, 11);
    assert_eq!(got.runtime_s, 3540);
    assert_eq!(got.air_date, "2002-06-02");
    assert_eq!(got.locked_fields, vec!["title".to_string()]);
    let zero = store.find_episode(&first.id, 2).await.expect("find");
    assert_eq!(zero.absolute_number, 0);
    let episodes = store.list_episodes(&first.id).await.expect("episodes");
    assert_eq!(
        episodes.iter().map(|e| e.number).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert!(matches!(
        store.find_episode(&first.id, 9).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.get_episode("nope").await,
        Err(Error::NotFound)
    ));

    // Updating keeps the id and the added timestamp.
    episode.title = "The Target (updated)".to_string();
    episode.match_status = MATCH_MATCHED.to_string();
    store.save_episode(&mut episode).await.expect("update");
    let updated = store.get_episode(&episode.id).await.expect("get");
    assert_eq!(updated.title, "The Target (updated)");
    assert_eq!(updated.match_status, MATCH_MATCHED);

    let mut ghost = Episode {
        id: "nope".to_string(),
        season_id: first.id.clone(),
        series_id: series.id.clone(),
        number: 7,
        title: "Ghost".to_string(),
        ..Episode::default()
    };
    assert!(matches!(
        store.save_episode(&mut ghost).await,
        Err(Error::NotFound)
    ));
    let mut bad = Episode {
        season_id: "nope".to_string(),
        series_id: series.id.clone(),
        number: 1,
        title: "Bad".to_string(),
        ..Episode::default()
    };
    assert!(
        store.save_episode(&mut bad).await.is_err(),
        "saved an episode in an unknown season"
    );
}

#[tokio::test]
async fn list_episode_files() {
    let (store, _db) = store().await;
    let library = show_library(&store).await;
    let series = series(&store, &library, "The Wire", 2002).await;
    let season = season(&store, &series, 1).await;
    let episode = episode(&store, &season, 1, "Pilot").await;
    let other = super::episode(&store, &season, 2, "The Detail").await;

    assert!(store
        .list_episode_files(&episode.id)
        .await
        .expect("empty")
        .is_empty());
    episode_file(&store, &library, &episode, "b.mkv").await;
    episode_file(&store, &library, &episode, "a.mkv").await;
    let removed = episode_file(&store, &library, &episode, "c.mkv").await;
    episode_file(&store, &library, &other, "other.mkv").await;
    store
        .mark_file_removed(&removed.id, Timestamp(3_000))
        .await
        .expect("remove");

    let files = store.list_episode_files(&episode.id).await.expect("files");
    let rels: Vec<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
    assert_eq!(rels, vec!["a.mkv", "b.mkv"]);
    let other_files = store.list_episode_files(&other.id).await.expect("other");
    assert_eq!(other_files.len(), 1);
    assert_eq!(other_files[0].rel_path, "other.mkv");
}

#[tokio::test]
async fn show_cascade() {
    let (store, db) = store().await;
    let library = show_library(&store).await;
    let series = series(&store, &library, "The Wire", 2002).await;
    let season = season(&store, &series, 1).await;
    let episode = episode(&store, &season, 1, "Pilot").await;
    episode_file(&store, &library, &episode, "s01e01.mkv").await;
    db.query(
        "INSERT INTO series_provider_data (series_id, provider, fetched_at, payload) VALUES (?, 'tmdb', 1, '{}')",
    )
    .bind(series.id.clone())
    .execute(db.db())
    .await
    .expect("provider data");

    // Deleting the series cascades its seasons, episodes and provider data.
    db.query("DELETE FROM series WHERE id = ?")
        .bind(series.id.clone())
        .execute(db.db())
        .await
        .expect("delete");
    for table in ["seasons", "episodes", "series_provider_data"] {
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) AS n FROM {table} WHERE series_id = ?"),
                &[series.id.clone().into()],
            )
            .await,
            0,
            "{table} rows after series delete"
        );
    }
    // video_files has no foreign key to its owner, matching movies, so the file
    // row survives until the scanner purges it.
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) AS n FROM video_files WHERE owner_kind = ? AND owner_id = ?",
            &[OWNER_EPISODE.into(), episode.id.clone().into()],
        )
        .await,
        1
    );

    // Deleting a library cascades its series.
    let deadwood = super::series(&store, &library, "Deadwood", 2004).await;
    super::season(&store, &deadwood, 1).await;
    db.query("DELETE FROM libraries WHERE id = ?")
        .bind(library.id.clone())
        .execute(db.db())
        .await
        .expect("delete library");
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) AS n FROM series WHERE id = ?",
            &[deadwood.id.clone().into()],
        )
        .await,
        0
    );
}

#[tokio::test]
async fn track_details_round_trip() {
    let (store, _db) = store().await;
    let library = library(&store).await;
    let movie = movie(&store, &library, "Arrival", 2016).await;

    let mut file = VideoFile {
        owner_kind: OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: "Arrival.mkv".to_string(),
        size: 100,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        ..VideoFile::default()
    };
    let mut tracks = vec![
        Track {
            r#type: "video".to_string(),
            number: 1,
            codec: "hevc".to_string(),
            width: 3840,
            height: 2160,
            default: true,
            hdr_format: "dolby_vision".to_string(),
            ..Track::default()
        },
        Track {
            r#type: "audio".to_string(),
            number: 1,
            codec: "truehd".to_string(),
            channels: 8,
            default: true,
            profile: "truehd".to_string(),
            ..Track::default()
        },
        Track {
            r#type: "audio".to_string(),
            number: 2,
            codec: "aac".to_string(),
            channels: 2,
            ..Track::default()
        },
    ];
    store
        .save_video_file(&mut file, &mut tracks)
        .await
        .expect("save");

    let saved = store.list_tracks(&file.id).await.expect("tracks");
    assert_eq!(saved.len(), 3);
    // ListTracks orders by type, so the audio tracks come before the video.
    let (truehd, aac, video) = (&saved[0], &saved[1], &saved[2]);
    assert_eq!(video.hdr_format, "dolby_vision");
    assert_eq!(video.profile, "");
    assert_eq!(truehd.profile, "truehd");
    assert_eq!(truehd.hdr_format, "");
    assert_eq!(aac.hdr_format, "");
    assert_eq!(aac.profile, "");
}

// --- title lists -------------------------------------------------------

/// The fixture of the title list tests: two movie libraries and a shows
/// library, three movies and one series, all with a live file. Movies are
/// created in the order Alpha, Bravo, Charlie; the series last, as Delta.
pub(crate) struct TitleWorld {
    films: Library,
    shows: Library,
    alpha: Movie,
    delta: Series,
}

pub(crate) async fn title_world(store: &Store, db: &dbtest::TestDb) -> TitleWorld {
    let films = library_named(store, "Films", KIND_MOVIES).await;
    let films2 = library_named(store, "Films two", KIND_MOVIES).await;
    let shows = library_named(store, "Shows", KIND_SHOWS).await;
    let alpha = movie(store, &films, "Alpha", 2001).await;
    let bravo = movie(store, &films, "Bravo", 2005).await;
    let charlie = movie(store, &films2, "Charlie", 2005).await;
    let delta = series(store, &shows, "Delta", 2003).await;
    probed_file(store, &films, &alpha, "alpha.mkv").await;
    probed_file(store, &films, &bravo, "bravo.mkv").await;
    probed_file(store, &films2, &charlie, "charlie.mkv").await;
    let delta_season = season(store, &delta, 1).await;
    let delta_episode = episode(store, &delta_season, 1, "Pilot").await;
    file_of(
        store,
        OWNER_EPISODE,
        &delta_episode.id,
        &shows,
        "s01e01.mkv",
        true,
    )
    .await;

    set_movie_fields(
        db,
        &alpha.id,
        "2001-05-01",
        Some(7.5),
        &["Anime", "Drama"],
        true,
    )
    .await;
    set_movie_fields(db, &bravo.id, "2005-06-01", Some(9.1), &["Drama"], true).await;
    set_movie_fields(db, &charlie.id, "", None, &["Anime"], true).await;
    set_series_fields(db, &delta.id, "2003-03-03", Some(9.5), &["Anime"], true).await;

    let _ = (films2, bravo, charlie);
    TitleWorld {
        films,
        shows,
        alpha,
        delta,
    }
}

pub(crate) fn title_names(rows: &[TitleListing]) -> Vec<String> {
    rows.iter()
        .map(|listing| {
            if listing.kind == TITLE_SERIES {
                listing.series.series.title.clone()
            } else {
                listing.movie.movie.title.clone()
            }
        })
        .collect()
}

pub(crate) fn all_scope() -> TitleScope {
    TitleScope {
        all: true,
        ..TitleScope::default()
    }
}

#[tokio::test]
async fn title_list_sorts_across_libraries() {
    let (store, db) = clock_store().await;
    title_world(&store, &db).await;

    let cases = [
        ("added_desc", vec!["Delta", "Charlie", "Bravo", "Alpha"]),
        ("release_desc", vec!["Bravo", "Delta", "Alpha", "Charlie"]),
        ("rating_desc", vec!["Delta", "Bravo", "Alpha", "Charlie"]),
        ("title", vec!["Alpha", "Bravo", "Charlie", "Delta"]),
    ];
    for (sort, want) in cases {
        let rows = store
            .list_titles(&TitleQuery {
                scope: all_scope(),
                sort: sort.to_string(),
                limit: 10,
                ..TitleQuery::default()
            })
            .await
            .expect("titles");
        assert_eq!(title_names(&rows), want, "{sort}");
    }
}

/// An episode of `season` with an air date (empty for none).
async fn dated_episode(store: &Store, season: &Season, number: i64, air_date: &str) -> Episode {
    let mut episode = Episode {
        season_id: season.id.clone(),
        series_id: season.series_id.clone(),
        number,
        title: format!("Episode {number}"),
        air_date: air_date.to_string(),
        ..Episode::default()
    };
    store.save_episode(&mut episode).await.expect("episode");
    episode
}

/// Every title of `sort`, one page of one row at a time.
async fn titles_paged_one_by_one(store: &Store, sort: &str) -> Vec<String> {
    let mut got = Vec::new();
    let mut after = None;
    for _ in 0..20 {
        let page = store
            .list_titles(&TitleQuery {
                scope: all_scope(),
                sort: sort.to_string(),
                after: after.clone(),
                limit: 1,
                ..TitleQuery::default()
            })
            .await
            .expect("page");
        let Some(last) = page.last() else {
            return got;
        };
        after = Some(TitleCursor {
            sort: sort.to_string(),
            key: last.key.clone(),
            id: last.id().to_string(),
        });
        got.extend(title_names(&page));
    }
    panic!("{sort}: pagination did not terminate");
}

/// The episode sorts count only episodes with a live file. An episode arrives
/// with its first file, removed files included, so an upgrade does not move
/// its series up. A movie in the same list sorts by its first file and its
/// release date.
#[tokio::test]
async fn title_list_episode_sorts() {
    let (store, db) = clock_store().await;
    let films = library_named(&store, "Films", KIND_MOVIES).await;
    let shows = library_named(&store, "Shows", KIND_SHOWS).await;
    let new_series = |title: &'static str| {
        let (store, shows) = (Arc::clone(&store), shows.clone());
        async move {
            let series = series(&store, &shows, title, 2000).await;
            let season = season(&store, &series, 1).await;
            (series, season)
        }
    };
    let (_, a_season) = new_series("Alpha").await;
    let (_, b_season) = new_series("Bravo").await;
    let (_, c_season) = new_series("Charlie").await;
    let (delta, d_season) = new_series("Delta").await;
    let mike = movie(&store, &films, "Mike", 2020).await;
    set_movie_fields(&db, &mike.id, "2020-06-01", None, &[], true).await;
    // Delta's own first air date is the newest; the episode sorts ignore it.
    set_series_fields(&db, &delta.id, "2025-01-01", None, &[], true).await;

    let a1 = dated_episode(&store, &a_season, 1, "2020-01-01").await;
    let a2 = dated_episode(&store, &a_season, 2, "2020-02-01").await;
    // Aired later, but has no file.
    dated_episode(&store, &a_season, 3, "2030-01-01").await;
    let b1 = dated_episode(&store, &b_season, 1, "2021-05-01").await;
    let b2 = dated_episode(&store, &b_season, 2, "2031-01-01").await;
    let c1 = dated_episode(&store, &c_season, 1, "2019-06-01").await;
    let d1 = dated_episode(&store, &d_season, 1, "").await;

    // Files arrive in this order; the clock ticks on every write.
    let ep_file = |episode: &Episode, rel: &str| {
        let (store, shows, id, rel) = (
            Arc::clone(&store),
            shows.clone(),
            episode.id.clone(),
            rel.to_string(),
        );
        async move { file_of(&store, OWNER_EPISODE, &id, &shows, &rel, true).await }
    };
    ep_file(&d1, "d1.mkv").await;
    let c_original = ep_file(&c1, "c1-720p.mkv").await;
    ep_file(&a1, "a1.mkv").await;
    probed_file(&store, &films, &mike, "mike.mkv").await;
    ep_file(&b1, "b1.mkv").await;
    ep_file(&a2, "a2.mkv").await;
    // Charlie's episode is upgraded after everything else: the new file is the
    // newest row, and the original is removed.
    ep_file(&c1, "c1-1080p.mkv").await;
    store
        .mark_file_removed(&c_original.id, Timestamp(1))
        .await
        .expect("remove original");
    // Bravo's second episode had a file, the newest of all, but lost it.
    let b2_file = ep_file(&b2, "b2.mkv").await;
    store
        .mark_file_removed(&b2_file.id, Timestamp(1))
        .await
        .expect("remove b2");

    let cases = [
        (
            "episode_added_desc",
            vec!["Alpha", "Bravo", "Mike", "Charlie", "Delta"],
        ),
        (
            "episode_aired_desc",
            vec!["Bravo", "Mike", "Alpha", "Charlie", "Delta"],
        ),
    ];
    for (sort, want) in cases {
        let rows = store
            .list_titles(&TitleQuery {
                scope: all_scope(),
                sort: sort.to_string(),
                limit: 10,
                ..TitleQuery::default()
            })
            .await
            .expect("titles");
        assert_eq!(title_names(&rows), want, "{sort}");
        assert_eq!(
            titles_paged_one_by_one(&store, sort).await,
            want,
            "{sort} paged"
        );
    }
}

#[tokio::test]
async fn title_list_pages_by_key_without_repeats() {
    let (store, db) = clock_store().await;
    title_world(&store, &db).await;

    for sort in [
        "added_desc",
        "release_desc",
        "rating_desc",
        "episode_added_desc",
        "episode_aired_desc",
        "title",
    ] {
        let full = store
            .list_titles(&TitleQuery {
                scope: all_scope(),
                sort: sort.to_string(),
                limit: 10,
                ..TitleQuery::default()
            })
            .await
            .expect("full");
        let mut got = Vec::new();
        let mut after = None;
        for _ in 0..10 {
            let page = store
                .list_titles(&TitleQuery {
                    scope: all_scope(),
                    sort: sort.to_string(),
                    after: after.clone(),
                    limit: 1,
                    ..TitleQuery::default()
                })
                .await
                .expect("page");
            if page.is_empty() {
                break;
            }
            got.extend(title_names(&page));
            let last = page.last().expect("row");
            after = Some(TitleCursor {
                sort: sort.to_string(),
                key: last.key.clone(),
                id: last.id().to_string(),
            });
        }
        assert_eq!(got, title_names(&full), "{sort} paged");
    }
}

#[tokio::test]
async fn title_list_scope_and_filters_are_anded() {
    let (store, db) = clock_store().await;
    let world = title_world(&store, &db).await;
    // The tag table has no write API; a test writes the row directly.
    for (kind, id, at) in [
        (TITLE_MOVIE, &world.alpha.id, 1),
        (TITLE_SERIES, &world.delta.id, 2),
    ] {
        db.query(
            "INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES (?, ?, 'favourite', ?)",
        )
        .bind(kind)
        .bind(id.clone())
        .bind(at)
        .execute(db.db())
        .await
        .expect("tag");
    }

    let films = vec![world.films.id.clone()];
    let shows = vec![world.shows.id.clone()];
    let cases: Vec<(&str, TitleScope, TitleFilter, Vec<&str>)> = vec![
        (
            "nothing visible",
            TitleScope::default(),
            TitleFilter::default(),
            vec![],
        ),
        (
            "scope limits",
            TitleScope {
                all: false,
                libraries: films.clone(),
            },
            TitleFilter::default(),
            vec!["Bravo", "Alpha"],
        ),
        (
            "filter cannot widen the scope",
            TitleScope {
                all: false,
                libraries: films.clone(),
            },
            TitleFilter {
                library_ids: shows.clone(),
                ..TitleFilter::default()
            },
            vec![],
        ),
        (
            "admin filters by library",
            all_scope(),
            TitleFilter {
                library_ids: shows.clone(),
                ..TitleFilter::default()
            },
            vec!["Delta"],
        ),
        (
            "kind movie",
            all_scope(),
            TitleFilter {
                kind: TITLE_MOVIE.to_string(),
                ..TitleFilter::default()
            },
            vec!["Charlie", "Bravo", "Alpha"],
        ),
        (
            "kind series",
            all_scope(),
            TitleFilter {
                kind: TITLE_SERIES.to_string(),
                ..TitleFilter::default()
            },
            vec!["Delta"],
        ),
        (
            "year",
            all_scope(),
            TitleFilter {
                year: 2005,
                ..TitleFilter::default()
            },
            vec!["Charlie", "Bravo"],
        ),
        (
            "genre",
            all_scope(),
            TitleFilter {
                genre: "Anime".to_string(),
                ..TitleFilter::default()
            },
            vec!["Delta", "Charlie", "Alpha"],
        ),
        (
            "genre and year and library",
            all_scope(),
            TitleFilter {
                genre: "Anime".to_string(),
                year: 2001,
                library_ids: films.clone(),
                ..TitleFilter::default()
            },
            vec!["Alpha"],
        ),
        (
            "genre is exact",
            all_scope(),
            TitleFilter {
                genre: "Ani".to_string(),
                ..TitleFilter::default()
            },
            vec![],
        ),
        (
            "tag",
            all_scope(),
            TitleFilter {
                tag: "favourite".to_string(),
                ..TitleFilter::default()
            },
            vec!["Delta", "Alpha"],
        ),
        (
            "tag and kind",
            all_scope(),
            TitleFilter {
                tag: "favourite".to_string(),
                kind: TITLE_MOVIE.to_string(),
                ..TitleFilter::default()
            },
            vec!["Alpha"],
        ),
        (
            "collection never matches a series",
            all_scope(),
            TitleFilter {
                collection_id: "none".to_string(),
                kind: TITLE_SERIES.to_string(),
                ..TitleFilter::default()
            },
            vec![],
        ),
    ];
    for (name, scope, filter, want) in cases {
        let rows = store
            .list_titles(&TitleQuery {
                scope,
                filter,
                sort: "added_desc".to_string(),
                limit: 10,
                ..TitleQuery::default()
            })
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(title_names(&rows), want, "{name}");
    }
}

#[tokio::test]
async fn title_list_search_needs_one_library() {
    let (store, db) = clock_store().await;
    let world = title_world(&store, &db).await;

    let rows = store
        .list_titles(&TitleQuery {
            scope: all_scope(),
            filter: TitleFilter {
                library_ids: vec![world.films.id.clone()],
                ..TitleFilter::default()
            },
            sort: "title".to_string(),
            search: "brav".to_string(),
            limit: 10,
            ..TitleQuery::default()
        })
        .await
        .expect("search in one library");
    assert_eq!(title_names(&rows), vec!["Bravo"]);
    assert!(
        store
            .list_titles(&TitleQuery {
                scope: all_scope(),
                sort: "title".to_string(),
                search: "brav".to_string(),
                limit: 10,
                ..TitleQuery::default()
            })
            .await
            .is_err(),
        "search across every library: want an error"
    );
}

#[tokio::test]
async fn title_list_rejects_bad_cursors() {
    let (store, db) = clock_store().await;
    title_world(&store, &db).await;

    let cases = [
        ("cursor from another sort", "title", "added_desc", "1"),
        (
            "rating key is not a number",
            "rating_desc",
            "rating_desc",
            "high",
        ),
        (
            "added key is not an integer",
            "added_desc",
            "added_desc",
            "soon",
        ),
        (
            "cursor from the other episode sort",
            "episode_added_desc",
            "episode_aired_desc",
            "2020-01-01",
        ),
        (
            "episode added key is not an integer",
            "episode_added_desc",
            "episode_added_desc",
            "soon",
        ),
    ];
    for (name, sort, cursor_sort, key) in cases {
        let result = store
            .list_titles(&TitleQuery {
                scope: all_scope(),
                sort: sort.to_string(),
                after: Some(TitleCursor {
                    sort: cursor_sort.to_string(),
                    key: key.to_string(),
                    id: "x".to_string(),
                }),
                limit: 2,
                ..TitleQuery::default()
            })
            .await;
        assert!(
            matches!(result, Err(Error::BadCursor)),
            "{name}: got {:?}",
            result.map(|rows| rows.len())
        );
    }
    assert!(matches!(
        TitleCursor {
            sort: "rating_desc".to_string(),
            key: "high".to_string(),
            id: String::new(),
        }
        .valid(),
        Err(Error::BadCursor)
    ));
    assert!(TitleCursor {
        sort: "title".to_string(),
        key: "Alpha".to_string(),
        id: String::new(),
    }
    .valid()
    .is_ok());
}

/// On SQLite, every sort and the filters it may combine with read their rows
/// from an index in order: no temp b-tree sorts the matching rows.
#[tokio::test]
async fn title_list_plans_use_indexes() {
    let (store, db) = clock_store().await;
    if db.db().is_postgres() {
        return; // the plan check is SQLite only
    }
    title_world(&store, &db).await;

    let filters: Vec<(&str, TitleFilter)> = vec![
        ("none", TitleFilter::default()),
        (
            "year",
            TitleFilter {
                year: 2005,
                ..TitleFilter::default()
            },
        ),
        (
            "collection",
            TitleFilter {
                collection_id: "c1".to_string(),
                ..TitleFilter::default()
            },
        ),
        (
            "tag",
            TitleFilter {
                tag: "favourite".to_string(),
                ..TitleFilter::default()
            },
        ),
    ];
    // The episode sorts are left out: their keys are aggregates over a
    // title's episodes and files, which no index on the title table can hold,
    // so those sorts order the matching titles in memory by design.
    for sort in ["added_desc", "release_desc", "rating_desc", "title"] {
        for kind in [TITLE_MOVIE, TITLE_SERIES] {
            for library in ["", "lib"] {
                for (name, filter) in &filters {
                    // A collection holds few titles: its members sort in memory.
                    if *name == "collection" && (kind == TITLE_SERIES || sort != "added_desc") {
                        continue;
                    }
                    let query = TitleQuery {
                        scope: all_scope(),
                        filter: filter.clone(),
                        sort: sort.to_string(),
                        limit: 10,
                        ..TitleQuery::default()
                    };
                    let (sql, args) = store
                        .title_branch_sql_for_test(&query, kind, library)
                        .expect("sql");
                    let mut plan_query = db.query(&format!("EXPLAIN QUERY PLAN {sql}"));
                    for arg in args {
                        plan_query = plan_query.bind(arg);
                    }
                    let rows = plan_query.fetch_all(db.db()).await.expect("explain");
                    let plan: String = rows
                        .iter()
                        .map(|row| row.get::<String>("detail").expect("detail"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    assert!(
                        !plan.contains("TEMP B-TREE"),
                        "sort {sort}, {kind}, library {library:?}, filter {name} sorts in memory:\n{plan}"
                    );
                }
            }
        }
    }
}

// --- benchmark ---------------------------------------------------------

/// The Go benchmark `BenchmarkStampFiles500k`: 500,000 file rows stamped 500 at
/// a time on a file-backed SQLite database. Run with
/// `cargo test -p moss --lib stamp_files_500k -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "benchmark: builds 500k rows"]
async fn stamp_files_500k() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("bench.db");
    let db = moss_platform::db::open_sqlite(&path.to_string_lossy())
        .await
        .expect("open");
    db.migrate().await.expect("migrate");
    let store = Store::new(db.clone());
    let mut library = Library {
        name: "Big".to_string(),
        kind: KIND_MOVIES.to_string(),
        root_path: "/big".to_string(),
        ..Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    const ROWS: usize = 500_000;
    let mut tx = db.begin().await.expect("begin");
    for i in 0..ROWS {
        tx.execute(
            tx.query(
                "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) \
                 VALUES (?, 'movie', ?, ?, ?, 1, 1, 'v', 1)",
            )
            .bind(format!("file-{i:07}"))
            .bind(format!("movie-{i:07}"))
            .bind(library.id.clone())
            .bind(format!("Movies/Film {i:07} (2000)/Film {i:07} (2000).mkv")),
        )
        .await
        .expect("insert");
    }
    tx.commit().await.expect("commit");
    let ids: Vec<String> = (0..ROWS).map(|i| format!("file-{i:07}")).collect();
    let start = std::time::Instant::now();
    let scan_id = "scan-0";
    for chunk in ids.chunks(500) {
        store.stamp_files(chunk, scan_id).await.expect("stamp");
    }
    let elapsed = start.elapsed();
    let left = store
        .unstamped_files(&library.id, scan_id)
        .await
        .expect("unstamped");
    assert!(
        left.is_empty(),
        "unstamped after a full stamp: {}",
        left.len()
    );
    println!(
        "stamp_files_500k: {:.3}s total, {:.1} µs/row",
        elapsed.as_secs_f64(),
        elapsed.as_micros() as f64 / ROWS as f64
    );
}
