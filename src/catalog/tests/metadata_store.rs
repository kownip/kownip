//! The catalog writes a metadata refresh and a scan perform. Ports of the
//! write half of `internal/catalog/metadata_test.go`, `credits_test.go` and
//! `titles_test.go`.

use std::sync::Arc;

use crate::catalog::*;
use moss_platform::timestamp::Timestamp;

use super::{count, episode, library, movie, season, series, store};

fn full_update() -> MovieUpdate {
    MovieUpdate {
        title: "Heat".to_string(),
        sort_title: "heat".to_string(),
        original_title: "Heat (orig)".to_string(),
        original_language: "en".to_string(),
        year: 1995,
        release_date: "1995-12-15".to_string(),
        runtime_s: 10200,
        status: "Released".to_string(),
        overview: "A crew.".to_string(),
        tagline: "A Los Angeles crime saga".to_string(),
        homepage: "https://example.com".to_string(),
        content_rating: "R".to_string(),
        adult: true,
        ratings: r#"[{"source":"tmdb","value":8.2,"votes":100}]"#.to_string(),
        genres: vec!["Crime".to_string(), "Drama".to_string()],
        keywords: vec!["heist".to_string()],
        production_companies: vec!["Regency".to_string()],
        production_countries: vec!["US".to_string()],
        spoken_languages: vec!["en".to_string(), "es".to_string()],
        collection_name: "Collection".to_string(),
        match_status: MATCH_MANUAL.to_string(),
        ..MovieUpdate::default()
    }
}

#[tokio::test]
async fn apply_movie_metadata_round_trip() {
    let db = moss_platform::db::dbtest::open_test_db().await;
    let mut store = Store::new(db.db().clone());
    let stamp = Timestamp(1_700_000_000_000);
    store.set_clock(Some(Arc::new(move || stamp.0)));
    let store = Arc::new(store);
    let lib = library(&store).await;
    let m = movie(&store, &lib, "heat", 0).await;
    let update = full_update();
    store
        .apply_movie_metadata(&m.id, &update)
        .await
        .expect("apply");
    let got = store.get_movie(&m.id).await.expect("movie");
    assert_eq!(got.title, update.title);
    assert_eq!(got.sort_title, update.sort_title);
    assert_eq!(got.year, update.year);
    assert_eq!(got.match_status, MATCH_MANUAL);
    assert_eq!(got.added_at, stamp);
    assert_eq!(got.updated_at, stamp);
    assert_eq!(got.original_title, update.original_title);
    assert_eq!(got.release_date, update.release_date);
    assert_eq!(got.runtime_s, update.runtime_s);
    assert_eq!(got.overview, update.overview);
    assert_eq!(got.tagline, update.tagline);
    assert_eq!(got.homepage, update.homepage);
    assert_eq!(got.content_rating, update.content_rating);
    assert!(got.adult);
    assert_eq!(got.ratings, update.ratings);
    assert_eq!(got.genres, update.genres);
    assert_eq!(got.keywords, update.keywords);
    assert_eq!(got.production_countries, update.production_countries);
    assert_eq!(got.spoken_languages, update.spoken_languages);
    assert_eq!(got.collection_name, update.collection_name);
    assert_eq!(got.metadata_updated_at, stamp);
    let found = store
        .find_movie(&m.library_id, "Heat", 1995)
        .await
        .expect("find");
    assert_eq!(found.id, got.id);
    assert_eq!(found.title, got.title);
}

#[tokio::test]
async fn apply_movie_metadata_timestamps_and_default_status() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "A", 2000).await;
    let before = store.get_movie(&m.id).await.expect("movie");
    assert!(before.metadata_updated_at.is_zero());
    assert_eq!(before.match_status, MATCH_UNMATCHED);
    // The store's clock is the system clock here; a later write stamps a later
    // time.
    let later = Timestamp(before.added_at.0 + 5000);
    let mut clocked = Store::new(store.db().clone());
    clocked.set_clock(Some(Arc::new(move || later.0)));
    clocked
        .apply_movie_metadata(
            &m.id,
            &MovieUpdate {
                title: "A".to_string(),
                sort_title: "a".to_string(),
                ..MovieUpdate::default()
            },
        )
        .await
        .expect("apply");
    let got = store.get_movie(&m.id).await.expect("movie");
    assert_eq!(got.match_status, MATCH_MATCHED);
    assert_eq!(got.metadata_updated_at, later);
    assert_eq!(got.updated_at, later);
    assert_eq!(got.added_at, m.added_at);
    // Empty values overwrite.
    assert_eq!(got.year, 0);
    let error = store
        .apply_movie_metadata(
            &m.id,
            &MovieUpdate {
                title: "A".to_string(),
                match_status: "bogus".to_string(),
                ..MovieUpdate::default()
            },
        )
        .await
        .expect_err("invalid status");
    assert!(
        error.to_string().contains("invalid match status"),
        "{error}"
    );
}

#[tokio::test]
async fn apply_movie_metadata_unknown_movie() {
    let (store, _db) = store().await;
    let error = store
        .apply_movie_metadata("nope", &full_update())
        .await
        .expect_err("unknown movie");
    assert!(matches!(error, Error::NotFound), "{error}");
}

#[tokio::test]
async fn apply_movie_metadata_locked_fields() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "Mine", 2001).await;
    let locked = vec![
        "title".to_string(),
        "overview".to_string(),
        "genres".to_string(),
        "ratings".to_string(),
    ];
    store.set_locked_fields(&m.id, &locked).await.expect("lock");
    store
        .apply_movie_metadata(&m.id, &full_update())
        .await
        .expect("apply");
    let got = store.get_movie(&m.id).await.expect("movie");
    assert_eq!(got.title, "Mine");
    assert_eq!(got.overview, "");
    assert!(got.genres.is_empty());
    assert_eq!(got.ratings, "");
    assert_eq!(got.sort_title, "heat");
    assert!(!got.tagline.is_empty());
    assert!(!got.keywords.is_empty());
    assert_eq!(got.year, 1995);
    assert_eq!(got.locked_fields, locked);

    store.set_locked_fields(&m.id, &[]).await.expect("unlock");
    store
        .apply_movie_metadata(&m.id, &full_update())
        .await
        .expect("apply");
    let got = store.get_movie(&m.id).await.expect("movie");
    assert_eq!(got.title, "Heat");
    assert_eq!(got.overview, "A crew.");
    assert!(got.locked_fields.is_empty());
}

#[tokio::test]
async fn nil_versus_empty_lists() {
    let (store, db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "L", 0).await;
    let mut update = full_update();
    update.genres = Vec::new();
    update.keywords = Vec::new();
    update.production_companies = Vec::new();
    update.production_countries = Vec::new();
    update.spoken_languages = Vec::new();
    update.ratings = String::new();
    store
        .apply_movie_metadata(&m.id, &update)
        .await
        .expect("apply");
    let got = store.get_movie(&m.id).await.expect("movie");
    assert!(got.genres.is_empty());
    assert!(got.keywords.is_empty());
    assert!(got.ratings.is_empty());
    let n = count(
        &db,
        "SELECT COUNT(*) AS n FROM movies WHERE genres IS NULL AND ratings IS NULL",
        &[],
    )
    .await;
    assert_eq!(n, 1);
}

#[tokio::test]
async fn match_status_and_lock_helpers() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "H", 0).await;
    for status in [MATCH_MATCHED, MATCH_MANUAL, MATCH_UNMATCHED] {
        store.set_match_status(&m.id, status).await.expect("status");
        let got = store.get_movie(&m.id).await.expect("movie");
        assert_eq!(got.match_status, status);
    }
    assert!(store.set_match_status(&m.id, "weird").await.is_err());
    assert!(matches!(
        store.set_match_status("nope", MATCH_MANUAL).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store
            .set_locked_fields("nope", &["title".to_string()])
            .await,
        Err(Error::NotFound)
    ));
    store
        .set_locked_fields(&m.id, &["title".to_string()])
        .await
        .expect("lock");
    let got = store.get_movie(&m.id).await.expect("movie");
    assert_eq!(got.locked_fields, vec!["title".to_string()]);
}

#[tokio::test]
async fn external_i_ds() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "X", 0).await;
    let ids = store.external_ids(OWNER_MOVIE, &m.id).await.expect("ids");
    assert!(ids.is_empty());
    store
        .set_external_id(OWNER_MOVIE, &m.id, "tmdb", "603")
        .await
        .expect("set");
    store
        .set_external_id(OWNER_MOVIE, &m.id, "imdb", "tt0133093")
        .await
        .expect("set");
    let ids = store.external_ids(OWNER_MOVIE, &m.id).await.expect("ids");
    assert_eq!(ids.get("tmdb"), Some(&"603".to_string()));
    assert_eq!(ids.get("imdb"), Some(&"tt0133093".to_string()));
    // Replacing the same provider keeps one row.
    store
        .set_external_id(OWNER_MOVIE, &m.id, "tmdb", "604")
        .await
        .expect("replace");
    assert_eq!(
        store
            .find_by_external_id(OWNER_MOVIE, "tmdb", "604")
            .await
            .expect("find"),
        m.id
    );
    assert!(matches!(
        store.find_by_external_id(OWNER_MOVIE, "tmdb", "603").await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn provider_data() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "X", 0).await;
    assert!(matches!(
        store.provider_data(&m.id, "tmdb").await,
        Err(Error::NotFound)
    ));
    let at = Timestamp(1_700_000_000_000);
    store
        .save_provider_data(&m.id, "tmdb", at, br#"{"id":603}"#)
        .await
        .expect("save");
    let (payload, fetched) = store.provider_data(&m.id, "tmdb").await.expect("data");
    assert_eq!(payload, br#"{"id":603}"#);
    assert_eq!(fetched, at);
    // Replacing updates both columns.
    store
        .save_provider_data(&m.id, "tmdb", Timestamp(at.0 + 1), br#"{"id":604}"#)
        .await
        .expect("replace");
    let (payload, fetched) = store.provider_data(&m.id, "tmdb").await.expect("data");
    assert_eq!(payload, br#"{"id":604}"#);
    assert_eq!(fetched, Timestamp(at.0 + 1));
}

#[tokio::test]
async fn replace_images() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "X", 0).await;
    let first = Image {
        kind: IMAGE_POSTER.to_string(),
        file_path: "images/x/poster.jpg".to_string(),
        source_url: "https://example/poster.jpg".to_string(),
        ..Image::default()
    };
    store
        .replace_images(
            OWNER_MOVIE,
            &m.id,
            IMAGE_POSTER,
            std::slice::from_ref(&first),
        )
        .await
        .expect("images");
    let images = store.list_images(OWNER_MOVIE, &m.id).await.expect("list");
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].file_path, "images/x/poster.jpg");
    assert_eq!(images[0].source_url, "https://example/poster.jpg");
    // Two posters: the order is the caller's.
    let second = Image {
        kind: IMAGE_POSTER.to_string(),
        file_path: "images/x/poster2.jpg".to_string(),
        ..Image::default()
    };
    store
        .replace_images(
            OWNER_MOVIE,
            &m.id,
            IMAGE_POSTER,
            &[first.clone(), second.clone()],
        )
        .await
        .expect("images");
    let images = store.list_images(OWNER_MOVIE, &m.id).await.expect("list");
    let paths: Vec<&str> = images.iter().map(|i| i.file_path.as_str()).collect();
    assert_eq!(paths, vec!["images/x/poster.jpg", "images/x/poster2.jpg"]);
    // A different kind is untouched by a replace.
    store
        .replace_images(OWNER_MOVIE, &m.id, IMAGE_BACKDROP, &[])
        .await
        .expect("backdrops");
    let images = store.list_images(OWNER_MOVIE, &m.id).await.expect("list");
    assert_eq!(images.len(), 2);
}

#[tokio::test]
async fn provider_sync_round_trip() {
    let (store, _db) = store().await;
    assert!(store
        .provider_sync_at("tmdb", "changes")
        .await
        .expect("sync")
        .is_none());
    let at = Timestamp(1_700_000_000_000);
    store
        .set_provider_sync_at("tmdb", "changes", at)
        .await
        .expect("set");
    assert_eq!(
        store
            .provider_sync_at("tmdb", "changes")
            .await
            .expect("sync"),
        Some(at)
    );
    store
        .set_provider_sync_at("tmdb", "changes", Timestamp(at.0 + 1))
        .await
        .expect("replace");
    assert_eq!(
        store
            .provider_sync_at("tmdb", "changes")
            .await
            .expect("sync"),
        Some(Timestamp(at.0 + 1))
    );
    assert!(store
        .provider_sync_at("tmdb", "other")
        .await
        .expect("sync")
        .is_none());
}

#[tokio::test]
async fn apply_series_and_episode_metadata() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let ser = series(&store, &lib, "Show", 2011).await;
    let sn = season(&store, &ser, 1).await;
    let ep = episode(&store, &sn, 1, "").await;
    store
        .apply_series_metadata(
            &ser.id,
            &SeriesUpdate {
                title: "Game of Thrones".to_string(),
                sort_title: "game of thrones".to_string(),
                year: 2011,
                first_air_date: "2011-04-17".to_string(),
                networks: vec!["HBO".to_string()],
                ratings: r#"[{"source":"tmdb","value":9.0,"votes":5}]"#.to_string(),
                ..SeriesUpdate::default()
            },
        )
        .await
        .expect("series");
    let got = store.get_series(&ser.id).await.expect("series");
    assert_eq!(got.title, "Game of Thrones");
    assert_eq!(got.networks, vec!["HBO"]);
    assert_eq!(got.match_status, MATCH_MATCHED);
    assert!(!got.metadata_updated_at.is_zero());
    store
        .apply_episode_metadata(
            &ep.id,
            &EpisodeUpdate {
                absolute_number: 1,
                title: "Winter Is Coming".to_string(),
                overview: "Ned Stark is asked to serve the king.".to_string(),
                air_date: "2011-04-17".to_string(),
                runtime_s: 62 * 60,
                ..EpisodeUpdate::default()
            },
        )
        .await
        .expect("episode");
    let got = store.get_episode(&ep.id).await.expect("episode");
    assert_eq!(got.title, "Winter Is Coming");
    assert_eq!(got.runtime_s, 62 * 60);
    assert_eq!(got.match_status, MATCH_MATCHED);
    // A locked field is left alone.
    store
        .set_series_locked_fields(&ser.id, &["title".to_string()])
        .await
        .expect("lock");
    store
        .apply_series_metadata(
            &ser.id,
            &SeriesUpdate {
                title: "Other".to_string(),
                sort_title: "other".to_string(),
                ..SeriesUpdate::default()
            },
        )
        .await
        .expect("series");
    let got = store.get_series(&ser.id).await.expect("series");
    assert_eq!(got.title, "Game of Thrones");
    assert_eq!(got.sort_title, "other");
}

#[tokio::test]
async fn credits_replace_and_rollback() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "X", 0).await;
    let credit = Credit {
        provider: "tmdb".to_string(),
        provider_id: "1".to_string(),
        credit_id: "c1".to_string(),
        name: "Keanu Reeves".to_string(),
        kind: "cast".to_string(),
        character: "Neo".to_string(),
        order: Some(0),
        ..Credit::default()
    };
    store
        .replace_credits(OWNER_MOVIE, &m.id, "tmdb", &[credit])
        .await
        .expect("credits");
    let credits = store
        .list_credits(OWNER_MOVIE, &m.id, "cast", 10)
        .await
        .expect("list");
    assert_eq!(credits.len(), 1);
    assert_eq!(credits[0].credit.name, "Keanu Reeves");
    assert_eq!(credits[0].credit.character, "Neo");
    // An invalid credit rejects the whole replace.
    let bad = vec![Credit {
        provider: "tmdb".to_string(),
        provider_id: "2".to_string(),
        kind: "weird".to_string(),
        ..Credit::default()
    }];
    assert!(store
        .replace_credits(OWNER_MOVIE, &m.id, "tmdb", &bad)
        .await
        .is_err());
    let credits = store
        .list_credits(OWNER_MOVIE, &m.id, "cast", 10)
        .await
        .expect("list");
    assert_eq!(credits.len(), 1, "the failed replace rolled back");
}

#[tokio::test]
async fn unprobed_files_lists_live_unprobed_files_by_path() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "X", 0).await;
    let mut first = crate::catalog::VideoFile {
        owner_kind: OWNER_MOVIE.to_string(),
        owner_id: m.id.clone(),
        library_id: lib.id.clone(),
        rel_path: "a.mkv".to_string(),
        version: "v1".to_string(),
        size: 10,
        ..VideoFile::default()
    };
    store
        .save_video_file(&mut first, &mut [])
        .await
        .expect("file");
    let mut second = crate::catalog::VideoFile {
        owner_kind: first.owner_kind.clone(),
        owner_id: first.owner_id.clone(),
        library_id: first.library_id.clone(),
        rel_path: "b.mkv".to_string(),
        version: "v1".to_string(),
        size: 20,
        ..VideoFile::default()
    };
    store
        .save_video_file(&mut second, &mut [])
        .await
        .expect("file");
    let (files, total) = store
        .unprobed_files(&lib.id, "", 0)
        .await
        .expect("unprobed");
    assert_eq!(total, 2);
    let paths: Vec<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
    assert_eq!(paths, vec!["a.mkv", "b.mkv"]);
    let (files, total) = store
        .unprobed_files(&lib.id, "a.mkv", 1)
        .await
        .expect("page");
    assert_eq!(total, 2);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].rel_path, "b.mkv");
    assert_eq!(files[0].size, 20);
}

#[tokio::test]
async fn files_by_path_returns_rows_keyed_by_path() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "X", 0).await;
    for rel in ["a.mkv", "b.mkv"] {
        let mut file = crate::catalog::VideoFile {
            owner_kind: OWNER_MOVIE.to_string(),
            owner_id: m.id.clone(),
            library_id: lib.id.clone(),
            rel_path: rel.to_string(),
            ..VideoFile::default()
        };
        store
            .save_video_file(&mut file, &mut [])
            .await
            .expect("file");
    }
    let found = store
        .files_by_path(&lib.id, &["a.mkv".to_string(), "missing.mkv".to_string()])
        .await
        .expect("files");
    assert_eq!(found.len(), 1);
    assert_eq!(
        found.get("a.mkv").map(|f| f.rel_path.as_str()),
        Some("a.mkv")
    );
}

#[tokio::test]
async fn locate_returns_the_root_and_path_of_a_live_file() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "X", 0).await;
    let mut file = crate::catalog::VideoFile {
        owner_kind: OWNER_MOVIE.to_string(),
        owner_id: m.id.clone(),
        library_id: lib.id.clone(),
        rel_path: "a.mkv".to_string(),
        ..VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    let (root, rel) = store.locate(&file.id).await.expect("locate");
    assert_eq!(root, lib.root_path);
    assert_eq!(rel, "a.mkv");
    store
        .mark_file_removed(&file.id, Timestamp(1_700_000_000_000))
        .await
        .expect("remove");
    assert!(matches!(store.locate(&file.id).await, Err(Error::NotFound)));
}

#[tokio::test]
async fn title_metadata_upsert_keeps_detailed_rows() {
    let (store, _db) = store().await;
    let mut title = TitleMetadata {
        kind: TITLE_MOVIE.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "603".to_string(),
        title: "The Matrix".to_string(),
        detailed: true,
        ..TitleMetadata::default()
    };
    store
        .upsert_title_metadata(&mut title)
        .await
        .expect("upsert");
    assert!(!title.id.is_empty());
    // A search result does not overwrite the detailed row, only its poster.
    let mut search = TitleMetadata {
        kind: TITLE_MOVIE.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "603".to_string(),
        title: "Not The Matrix".to_string(),
        poster_url: "https://example/poster.jpg".to_string(),
        popularity: 9.0,
        detailed: false,
        ..TitleMetadata::default()
    };
    store
        .upsert_title_metadata(&mut search)
        .await
        .expect("upsert search");
    assert_eq!(search.id, title.id);
    let got = store.get_title_metadata(&title.id).await.expect("title");
    assert_eq!(got.title, "The Matrix");
    assert_eq!(got.poster_url, "https://example/poster.jpg");
    // A detailed row replaces the fields.
    let mut detail = TitleMetadata {
        kind: TITLE_MOVIE.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "603".to_string(),
        title: "The Matrix".to_string(),
        overview: "A hacker learns the truth.".to_string(),
        detailed: true,
        aliases: vec![TitleAlias {
            language: "de".to_string(),
            text: "Matrix".to_string(),
            ..TitleAlias::default()
        }],
        ..TitleMetadata::default()
    };
    store
        .upsert_title_metadata(&mut detail)
        .await
        .expect("upsert");
    let got = store.get_title_metadata(&title.id).await.expect("title");
    assert_eq!(got.overview, "A hacker learns the truth.");
    assert_eq!(got.aliases.len(), 1);
    assert_eq!(got.aliases[0].language, "de");
}

#[tokio::test]
async fn wanted_title_survives_the_sweep() {
    let (store, _db) = store().await;
    let mut kept = TitleMetadata {
        kind: TITLE_SERIES.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "1".to_string(),
        title: "Wanted".to_string(),
        detailed: true,
        ..TitleMetadata::default()
    };
    store
        .upsert_title_metadata(&mut kept)
        .await
        .expect("upsert");
    let mut dropped = TitleMetadata {
        provider_id: "2".to_string(),
        title: "Unwanted".to_string(),
        ..kept.clone()
    };
    dropped.id = String::new();
    store
        .upsert_title_metadata(&mut dropped)
        .await
        .expect("upsert");
    store
        .set_title_wanted(&kept.id, true)
        .await
        .expect("wanted");
    let deleted = store
        .delete_title_metadata(&[kept.id.clone(), dropped.id.clone()])
        .await
        .expect("delete");
    assert_eq!(deleted.deleted, 1);
    store.get_title_metadata(&kept.id).await.expect("kept");
    assert!(store.get_title_metadata(&dropped.id).await.is_err());
}
