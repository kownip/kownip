//! The image download tests: ports of `images_test.go`, over the scripted
//! provider and a local media server.

use std::path::PathBuf;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::fake::{FakeStore, MediaServer, ScriptedProvider};
use super::store::Store as MetadataStore;
use super::*;
use moss_catalog::{Image, Movie};

fn fixed_now() -> Timestamp {
    Timestamp(1_767_323_045_000)
}

fn dune() -> Movie {
    Movie {
        id: "m1".to_string(),
        library_id: "lib".to_string(),
        title: "Dune".to_string(),
        year: 2021,
        match_status: moss_catalog::MATCH_UNMATCHED.to_string(),
        ..Movie::default()
    }
}

struct ImageSetup {
    service: Service,
    store: Arc<FakeStore>,
    server: MediaServer,
    dir: PathBuf,
}

/// A service over the media server, with the given poster and backdrop paths
/// (empty for none), as Go's `imgSetup`.
async fn image_setup(poster: &str, backdrop: &str) -> ImageSetup {
    let server = MediaServer::start().await;
    let mut info = MovieInfo {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        ..MovieInfo::default()
    };
    if !poster.is_empty() {
        info.posters = vec![
            ImageRef {
                url: format!("{}{}?api_key=SECRET", server.url, poster),
                ..ImageRef::default()
            },
            ImageRef {
                url: format!("{}/png", server.url),
                ..ImageRef::default()
            },
        ];
    }
    if !backdrop.is_empty() {
        info.backdrops = vec![ImageRef {
            url: format!("{}{}", server.url, backdrop),
            ..ImageRef::default()
        }];
    }
    let mut provider = ScriptedProvider::new("tmdb");
    provider.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    provider.infos.insert("1".to_string(), info);
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let dir = tempfile::tempdir().expect("data dir").keep();
    let service = Service::new(
        Arc::clone(&store) as Arc<dyn MetadataStore>,
        vec![Arc::new(provider) as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    ImageSetup {
        service,
        store,
        server,
        dir,
    }
}

fn images_by_kind(store: &FakeStore) -> std::collections::BTreeMap<String, Image> {
    store.with(|state| {
        state
            .images
            .get("m1")
            .map(|images| {
                images
                    .iter()
                    .map(|image| (image.kind.clone(), image.clone()))
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn all_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

#[tokio::test]
async fn image_download_happy_path() {
    let setup = image_setup("/poster", "/backdrop").await;
    let outcome = setup
        .service
        .refresh_movie("m1", &CancellationToken::new())
        .await;
    assert_eq!(outcome.0, Some(Outcome::Matched));
    assert!(outcome.1.is_none(), "{:?}", outcome.1);
    let images = images_by_kind(&setup.store);
    let poster = images[moss_catalog::IMAGE_POSTER].clone();
    let backdrop = images[moss_catalog::IMAGE_BACKDROP].clone();
    assert_eq!(poster.file_path, "images/m1/poster.jpg");
    assert_eq!(backdrop.file_path, "images/m1/backdrop.jpg");
    assert_eq!(
        poster.source_url,
        format!("{}/poster?api_key=SECRET", setup.server.url)
    );
    assert_eq!(poster.owner_kind, moss_catalog::OWNER_MOVIE);
    assert_eq!(poster.owner_id, "m1");
    assert_eq!(poster.created_at, fixed_now());
    for (rel, want) in [
        (poster.file_path.as_str(), "POSTER"),
        (backdrop.file_path.as_str(), "BACKDROP"),
    ] {
        let body = std::fs::read(setup.dir.join(rel)).expect("file");
        assert_eq!(String::from_utf8_lossy(&body), want, "{rel}");
    }
    let entries: Vec<_> = std::fs::read_dir(setup.dir.join("images/m1"))
        .expect("dir")
        .flatten()
        .collect();
    assert_eq!(entries.len(), 2, "leftover files");
}

#[tokio::test]
async fn image_rejected() {
    for path in ["/text", "/missing", "/big"] {
        let setup = image_setup(path, "").await;
        let outcome = setup
            .service
            .refresh_movie("m1", &CancellationToken::new())
            .await;
        // A download failure must not fail the refresh.
        assert_eq!(outcome.0, Some(Outcome::Matched), "{path}");
        assert!(outcome.1.is_none(), "{path}: {:?}", outcome.1);
        assert_eq!(setup.store.with(|state| state.applied.len()), 1, "{path}");
        assert!(images_by_kind(&setup.store).is_empty(), "{path}");
        let files = all_files(&setup.dir);
        assert!(files.is_empty(), "{path}: files left behind: {files:?}");
    }
}

#[tokio::test]
async fn image_extension_from_content_type() {
    let server = MediaServer::start().await;
    let mut provider = ScriptedProvider::new("tmdb");
    provider.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    provider.infos.insert(
        "1".to_string(),
        MovieInfo {
            external_id: "1".into(),
            title: "Dune".into(),
            year: 2021,
            posters: vec![ImageRef {
                url: format!("{}/png", server.url),
                ..ImageRef::default()
            }],
            ..MovieInfo::default()
        },
    );
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let dir = tempfile::tempdir().expect("dir").keep();
    let service = Service::new(
        Arc::clone(&store) as Arc<dyn MetadataStore>,
        vec![Arc::new(provider) as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    service.refresh_movie("m1", &CancellationToken::new()).await;
    assert_eq!(
        images_by_kind(&store)[moss_catalog::IMAGE_POSTER].file_path,
        "images/m1/poster.png"
    );
}

#[tokio::test]
async fn logo_downloaded_on_refresh() {
    let server = MediaServer::start().await;
    let mut provider = ScriptedProvider::new("tmdb");
    provider.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    provider.infos.insert(
        "1".to_string(),
        MovieInfo {
            external_id: "1".into(),
            title: "Dune".into(),
            year: 2021,
            logos: vec![ImageRef {
                url: format!("{}/png", server.url),
                ..ImageRef::default()
            }],
            ..MovieInfo::default()
        },
    );
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let dir = tempfile::tempdir().expect("dir").keep();
    let service = Service::new(
        Arc::clone(&store) as Arc<dyn MetadataStore>,
        vec![Arc::new(provider) as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    service.refresh_movie("m1", &CancellationToken::new()).await;
    let logo = images_by_kind(&store)[moss_catalog::IMAGE_LOGO].clone();
    assert_eq!(logo.file_path, "images/m1/logo.png");
    assert_eq!(logo.source_url, format!("{}/png", server.url));
    let body = std::fs::read(dir.join(&logo.file_path)).expect("logo");
    assert_eq!(String::from_utf8_lossy(&body), "PNG");
}

#[tokio::test]
async fn image_context_cancel() {
    let setup = image_setup("/poster", "").await;
    let cancel = CancellationToken::new();
    // Cancel as soon as the metadata is applied.
    *setup.store.cancel_on_apply.lock().expect("cancel") = Some(cancel.clone());
    let (outcome, error) = setup.service.refresh_movie("m1", &cancel).await;
    assert!(matches!(error, Some(Error::Canceled)), "{error:?}");
    assert_eq!(outcome, Some(Outcome::Matched));
    assert_eq!(setup.server.hits(), 0, "no request after the cancel");
    assert!(images_by_kind(&setup.store).is_empty());
}

#[tokio::test]
async fn image_not_redownloaded_when_source_matches() {
    let setup = image_setup("/poster", "/backdrop").await;
    let token = CancellationToken::new();
    setup.service.refresh_movie("m1", &token).await;
    assert_eq!(setup.server.hits(), 2);
    setup.service.refresh_movie("m1", &token).await;
    assert_eq!(setup.server.hits(), 2, "no new download");
    assert_eq!(setup.store.with(|state| state.replaced), 2);
    // File deleted: download again, only that one.
    std::fs::remove_file(setup.dir.join("images/m1/poster.jpg")).expect("remove");
    setup.service.refresh_movie("m1", &token).await;
    assert_eq!(setup.server.hits(), 3);
}

#[tokio::test]
async fn image_old_record_kept_when_new_download_fails() {
    let setup = image_setup("/poster", "").await;
    let token = CancellationToken::new();
    setup.service.refresh_movie("m1", &token).await;
    let old = images_by_kind(&setup.store)[moss_catalog::IMAGE_POSTER].clone();

    // A second service whose provider offers a different, broken poster.
    let mut provider = ScriptedProvider::new("tmdb");
    provider.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    provider.infos.insert(
        "1".to_string(),
        MovieInfo {
            external_id: "1".into(),
            title: "Dune".into(),
            year: 2021,
            posters: vec![ImageRef {
                url: format!("{}/missing", setup.server.url),
                ..ImageRef::default()
            }],
            ..MovieInfo::default()
        },
    );
    let service = Service::new(
        Arc::clone(&setup.store) as Arc<dyn MetadataStore>,
        vec![Arc::new(provider) as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: setup.dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    service.refresh_movie("m1", &token).await;
    assert_eq!(
        images_by_kind(&setup.store)[moss_catalog::IMAGE_POSTER],
        old,
        "the record changed"
    );
    let body = std::fs::read(setup.dir.join("images/m1/poster.jpg")).expect("poster");
    assert_eq!(String::from_utf8_lossy(&body), "POSTER");
}

#[tokio::test]
async fn image_replaced_with_new_extension_removes_old_file() {
    let setup = image_setup("/poster", "").await;
    let token = CancellationToken::new();
    setup.service.refresh_movie("m1", &token).await;

    let mut provider = ScriptedProvider::new("tmdb");
    provider.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    provider.infos.insert(
        "1".to_string(),
        MovieInfo {
            external_id: "1".into(),
            title: "Dune".into(),
            year: 2021,
            posters: vec![ImageRef {
                url: format!("{}/png", setup.server.url),
                ..ImageRef::default()
            }],
            ..MovieInfo::default()
        },
    );
    let service = Service::new(
        Arc::clone(&setup.store) as Arc<dyn MetadataStore>,
        vec![Arc::new(provider) as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: setup.dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    service.refresh_movie("m1", &token).await;
    assert_eq!(
        images_by_kind(&setup.store)[moss_catalog::IMAGE_POSTER].file_path,
        "images/m1/poster.png"
    );
    assert!(
        !setup.dir.join("images/m1/poster.jpg").exists(),
        "the old file is still present"
    );
}

/// A stored path that escapes the data directory must never be stat'ed or
/// deleted.
#[tokio::test]
async fn never_touches_files_outside_data_dir() {
    let outer = tempfile::tempdir().expect("outer").keep();
    let victim = outer.join("victim.jpg");
    std::fs::write(&victim, b"keep").expect("victim");
    let server = MediaServer::start().await;
    let mut provider = ScriptedProvider::new("tmdb");
    provider.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    provider.infos.insert(
        "1".to_string(),
        MovieInfo {
            external_id: "1".into(),
            title: "Dune".into(),
            year: 2021,
            posters: vec![ImageRef {
                url: format!("{}/poster", server.url),
                ..ImageRef::default()
            }],
            ..MovieInfo::default()
        },
    );
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let data_dir = outer.join("data");
    let service = Service::new(
        Arc::clone(&store) as Arc<dyn MetadataStore>,
        vec![Arc::new(provider) as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    store.with(|state| {
        state.images.insert(
            "m1".to_string(),
            vec![Image {
                kind: moss_catalog::IMAGE_POSTER.to_string(),
                file_path: "../victim.jpg".to_string(),
                source_url: format!("{}/poster", server.url),
                ..Image::default()
            }],
        );
    });

    service.refresh_movie("m1", &CancellationToken::new()).await;
    let body = std::fs::read(&victim).expect("victim kept");
    assert_eq!(String::from_utf8_lossy(&body), "keep");
    assert_eq!(
        images_by_kind(&store)[moss_catalog::IMAGE_POSTER].file_path,
        "images/m1/poster.jpg",
        "the stored path should have been re-downloaded inside the data dir"
    );
    assert_eq!(server.hits(), 1);
}

// --- art shared through the metadata row ----------------------------------

fn token() -> CancellationToken {
    CancellationToken::new()
}

/// A service over the real catalog store of `env`, writing into its data
/// directory, with `provider` as its one provider.
fn env_service(env: &moss_catalog::testing::Env, provider: ScriptedProvider) -> Service {
    env_service_at(env, provider, fixed_now)
}

fn env_service_at(
    env: &moss_catalog::testing::Env,
    provider: ScriptedProvider,
    now: fn() -> Timestamp,
) -> Service {
    Service::new(
        Arc::clone(&env.store) as Arc<dyn MetadataStore>,
        vec![Arc::new(provider) as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: env.data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service")
}

/// A TMDB provider that finds "Dune" (id 1) with the media server's poster.
fn dune_provider(server: &MediaServer) -> ScriptedProvider {
    let mut provider = ScriptedProvider::new("tmdb");
    provider.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    provider.infos.insert(
        "1".to_string(),
        MovieInfo {
            external_id: "1".into(),
            title: "Dune".into(),
            year: 2021,
            posters: vec![ImageRef {
                url: format!("{}/poster", server.url),
                ..ImageRef::default()
            }],
            ..MovieInfo::default()
        },
    );
    provider
}

async fn refresh_ok(service: &Service, id: &str) {
    let (_, error) = service.refresh_movie(id, &token()).await;
    assert!(error.is_none(), "refresh {id}: {error:?}");
}

async fn image_rows(env: &moss_catalog::testing::Env, owner_kind: &str) -> i64 {
    moss_catalog::testing::count(
        &env.db,
        "SELECT COUNT(*) AS n FROM images WHERE owner_kind = ?",
        &[owner_kind.into()],
    )
    .await
}

#[tokio::test]
async fn one_title_in_two_libraries_downloads_its_art_once() {
    let env = moss_catalog::testing::env().await;
    let server = MediaServer::start().await;
    let films = moss_catalog::testing::library(&env.store).await;
    let more =
        moss_catalog::testing::library_named(&env.store, "More Films", moss_catalog::KIND_MOVIES)
            .await;
    let a = moss_catalog::testing::movie(&env.store, &films, "Dune", 2021).await;
    let b = moss_catalog::testing::movie(&env.store, &more, "Dune", 2021).await;
    let service = env_service(&env, dune_provider(&server));
    refresh_ok(&service, &a.id).await;
    refresh_ok(&service, &b.id).await;

    assert_eq!(
        server.hits(),
        1,
        "the second library reuses the first download"
    );
    assert_eq!(image_rows(&env, moss_catalog::OWNER_MOVIE).await, 0);
    assert_eq!(image_rows(&env, moss_catalog::OWNER_METADATA).await, 1);
    for id in [&a.id, &b.id] {
        let reply = env.get(&format!("/images/movies/{id}/poster")).await;
        assert_eq!(reply.status, 200, "poster of {id}");
        assert_eq!(reply.body, b"POSTER");
    }
    let files = all_files(&env.data_dir.join("images"));
    assert_eq!(files.len(), 1, "one file on disk: {files:?}");

    // Deleting one library's row keeps the file the other still shows.
    let deleted = env.store.delete_movie(&a.id, &[]).await.expect("delete a");
    assert!(
        deleted.image_paths.is_empty(),
        "the shared poster is not the deleted row's: {:?}",
        deleted.image_paths
    );
    let reply = env.get(&format!("/images/movies/{}/poster", b.id)).await;
    assert_eq!(reply.status, 200);
    assert_eq!(image_rows(&env, moss_catalog::OWNER_METADATA).await, 1);

    // The last row going takes the metadata row and its art with it.
    let deleted = env.store.delete_movie(&b.id, &[]).await.expect("delete b");
    assert_eq!(deleted.image_paths.len(), 1, "{:?}", deleted.image_paths);
    assert_eq!(image_rows(&env, moss_catalog::OWNER_METADATA).await, 0);
}

#[tokio::test]
async fn sweep_deletes_a_title_row_with_its_own_and_child_art() {
    let env = moss_catalog::testing::env().await;
    let store = &env.store;
    let mut title = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_SERIES.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "77".to_string(),
        title: "Swept".to_string(),
        ..moss_catalog::TitleMetadata::default()
    };
    store
        .upsert_title_metadata(&mut title)
        .await
        .expect("title");
    let mut season = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_SEASON.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "77/s1".to_string(),
        parent_id: title.id.clone(),
        title: "Season 1".to_string(),
        ..moss_catalog::TitleMetadata::default()
    };
    store
        .upsert_title_metadata(&mut season)
        .await
        .expect("season");

    let mut sources = Vec::new();
    let mut variants = Vec::new();
    for owner in [&title.id, &season.id] {
        let rel = format!("images/{owner}/poster.jpg");
        let file = env.data_dir.join(&rel);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("image dir");
        std::fs::write(&file, b"POSTER").expect("image");
        let variant = env
            .data_dir
            .join(moss_catalog::image_sizes::CACHE_DIR)
            .join(&rel);
        std::fs::create_dir_all(&variant).expect("variant dir");
        std::fs::write(variant.join("w342.jpg"), b"SMALL").expect("variant");
        moss_catalog::testing::insert_image(
            &env.db,
            moss_catalog::OWNER_METADATA,
            owner,
            moss_catalog::IMAGE_POSTER,
            &rel,
        )
        .await;
        sources.push(file);
        variants.push(variant);
    }

    let later = env_service_at(&env, ScriptedProvider::new("tmdb"), || {
        Timestamp(fixed_now().0 + 400 * moss_platform::timestamp::DAY.0)
    });
    let swept = later
        .sweep_titles(
            moss_platform::timestamp::Duration(180 * moss_platform::timestamp::DAY.0),
            &token(),
        )
        .await
        .expect("sweep");
    assert_eq!(swept.deleted, 1);
    assert_eq!(image_rows(&env, moss_catalog::OWNER_METADATA).await, 0);
    for path in sources.iter().chain(&variants) {
        assert!(!path.exists(), "the sweep left {}", path.display());
    }
}

#[tokio::test]
async fn unmatched_movie_keeps_and_serves_its_own_art() {
    let env = moss_catalog::testing::env().await;
    let films = moss_catalog::testing::library(&env.store).await;
    let movie = moss_catalog::testing::movie(&env.store, &films, "Home Video", 2001).await;
    let rel = format!("images/{}/poster.jpg", movie.id);
    let file = env.data_dir.join(&rel);
    std::fs::create_dir_all(file.parent().expect("parent")).expect("image dir");
    std::fs::write(&file, b"OWN").expect("image");
    moss_catalog::testing::insert_image(
        &env.db,
        moss_catalog::OWNER_MOVIE,
        &movie.id,
        moss_catalog::IMAGE_POSTER,
        &rel,
    )
    .await;

    // A refresh that finds nothing leaves the library-owned art alone.
    let service = env_service(&env, ScriptedProvider::new("tmdb"));
    service.refresh_movie(&movie.id, &token()).await;
    let reply = env
        .get(&format!("/images/movies/{}/poster", movie.id))
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, b"OWN");
    assert_eq!(image_rows(&env, moss_catalog::OWNER_MOVIE).await, 1);
}

#[tokio::test]
async fn season_poster_is_stored_on_the_season_metadata_row() {
    let env = moss_catalog::testing::env().await;
    let server = MediaServer::start().await;
    let shows = moss_catalog::testing::show_library(&env.store).await;
    let series = moss_catalog::testing::series(&env.store, &shows, "Seasons", 2020).await;
    let season = moss_catalog::testing::season(&env.store, &series, 1).await;
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "44".into(),
        title: "Seasons".into(),
        year: 2020,
        seasons: vec![SeasonInfo {
            number: 1,
            ..SeasonInfo::default()
        }],
        ..SeriesInfo::default()
    };
    let mut provider = ScriptedProvider::new("tmdb");
    provider.series_search = vec![Candidate {
        external_id: "44".into(),
        title: "Seasons".into(),
        year: 2020,
        popularity: 1.0,
        ..Candidate::default()
    }];
    provider.series.insert("44".to_string(), info);
    provider.seasons.insert(
        ("44".to_string(), 1),
        SeasonInfo {
            number: 1,
            posters: vec![ImageRef {
                url: format!("{}/poster", server.url),
                ..ImageRef::default()
            }],
            ..SeasonInfo::default()
        },
    );
    let service = env_service(&env, provider);
    let (_, error) = service.refresh_series(&series.id, &token()).await;
    assert!(error.is_none(), "refresh: {error:?}");

    let on_metadata = moss_catalog::testing::count(
        &env.db,
        "SELECT COUNT(*) AS n FROM images i JOIN seasons s ON s.metadata_id = i.owner_id \
         WHERE s.id = ? AND i.owner_kind = ? AND i.kind = ?",
        &[
            season.id.clone().into(),
            moss_catalog::OWNER_METADATA.into(),
            moss_catalog::IMAGE_POSTER.into(),
        ],
    )
    .await;
    assert_eq!(on_metadata, 1, "the poster is on the season's metadata row");
    assert_eq!(image_rows(&env, moss_catalog::OWNER_SEASON).await, 0);
    let reply = env
        .get(&format!("/images/seasons/{}/poster", season.id))
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, b"POSTER");
}

/// A TMDB provider that finds the series "Shared" (id 55): one season with
/// one episode whose still is the media server's poster.
fn shared_series_provider(server: &MediaServer) -> ScriptedProvider {
    let mut provider = ScriptedProvider::new("tmdb");
    provider.series_search = vec![Candidate {
        external_id: "55".into(),
        title: "Shared".into(),
        year: 2020,
        popularity: 1.0,
        ..Candidate::default()
    }];
    provider.series.insert(
        "55".to_string(),
        SeriesInfo {
            provider: "tmdb".into(),
            external_id: "55".into(),
            title: "Shared".into(),
            year: 2020,
            seasons: vec![SeasonInfo {
                number: 1,
                ..SeasonInfo::default()
            }],
            ..SeriesInfo::default()
        },
    );
    provider.seasons.insert(
        ("55".to_string(), 1),
        SeasonInfo {
            number: 1,
            episodes: vec![EpisodeInfo {
                season_number: 1,
                number: 1,
                title: "Pilot".into(),
                stills: vec![ImageRef {
                    url: format!("{}/poster", server.url),
                    ..ImageRef::default()
                }],
                ..EpisodeInfo::default()
            }],
            ..SeasonInfo::default()
        },
    );
    provider
}

/// The `metadata_id` of an episode row.
async fn episode_link(env: &moss_catalog::testing::Env, episode_id: &str) -> Option<String> {
    let mut builder = env
        .db
        .db()
        .query("SELECT metadata_id FROM episodes WHERE id = ?");
    builder = builder.bind(episode_id.to_string());
    let row = builder.fetch_one(env.db.db()).await.expect("episode row");
    row.get::<Option<String>>("metadata_id")
        .expect("metadata_id")
}

#[tokio::test]
async fn one_episode_in_two_libraries_shares_its_guide_still() {
    let env = moss_catalog::testing::env().await;
    let server = MediaServer::start().await;
    let shows = moss_catalog::testing::show_library(&env.store).await;
    let more =
        moss_catalog::testing::library_named(&env.store, "More Shows", moss_catalog::KIND_SHOWS)
            .await;
    let mut episodes = Vec::new();
    let mut series_ids = Vec::new();
    for library in [&shows, &more] {
        let series = moss_catalog::testing::series(&env.store, library, "Shared", 2020).await;
        let season = moss_catalog::testing::season(&env.store, &series, 1).await;
        let episode = moss_catalog::testing::episode(&env.store, &season, 1, "Pilot").await;
        moss_catalog::testing::episode_file(
            &env.store,
            library,
            &episode,
            &format!("{}/s01e01.mkv", series.id),
        )
        .await;
        episodes.push(episode.id);
        series_ids.push(series.id);
    }
    let service = env_service(&env, shared_series_provider(&server));
    for id in &series_ids {
        let (_, error) = service.refresh_series(id, &token()).await;
        assert!(error.is_none(), "refresh {id}: {error:?}");
    }

    assert_eq!(server.hits(), 1, "the second library reuses the still");
    let guide = episode_link(&env, &episodes[0])
        .await
        .expect("the episode links its guide row");
    assert_eq!(
        episode_link(&env, &episodes[1]).await.as_deref(),
        Some(guide.as_str()),
        "both libraries' episodes link the same guide row"
    );
    let provider = moss_catalog::testing::count(
        &env.db,
        "SELECT COUNT(*) AS n FROM titles_metadata WHERE id = ? AND provider = ?",
        &[guide.clone().into(), "tmdb:guide".into()],
    )
    .await;
    assert_eq!(provider, 1, "the link is the guide row");
    let link_rows = moss_catalog::testing::count(
        &env.db,
        "SELECT COUNT(*) AS n FROM titles_metadata WHERE kind = ? AND provider NOT LIKE '%:guide'",
        &[moss_catalog::TITLE_EPISODE.into()],
    )
    .await;
    assert_eq!(link_rows, 0, "no episode link rows are created");
    let on_guide = moss_catalog::testing::count(
        &env.db,
        "SELECT COUNT(*) AS n FROM images WHERE owner_kind = ? AND owner_id = ?",
        &[moss_catalog::OWNER_METADATA.into(), guide.clone().into()],
    )
    .await;
    assert_eq!(on_guide, 1, "one image row, on the guide row");
    assert_eq!(image_rows(&env, moss_catalog::OWNER_EPISODE).await, 0);
    for id in &episodes {
        let reply = env.get(&format!("/images/episodes/{id}/thumb")).await;
        assert_eq!(reply.status, 200, "thumb of {id}");
        assert_eq!(reply.body, b"POSTER");
    }

    // A second refresh keeps the link and the still, and downloads nothing.
    let (_, error) = service.refresh_series(&series_ids[0], &token()).await;
    assert!(error.is_none(), "second refresh: {error:?}");
    assert_eq!(server.hits(), 1);
    assert_eq!(
        episode_link(&env, &episodes[0]).await.as_deref(),
        Some(guide.as_str())
    );
    assert_eq!(image_rows(&env, moss_catalog::OWNER_METADATA).await, 1);
    assert_eq!(all_files(&env.data_dir.join("images")).len(), 1);

    // Deleting one library keeps the still the other library shows.
    let deleted = env.store.delete_library(&shows.id).await.expect("delete");
    assert!(
        deleted.image_paths.is_empty(),
        "the shared still is not the library's: {:?}",
        deleted.image_paths
    );
    let reply = env
        .get(&format!("/images/episodes/{}/thumb", episodes[1]))
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, b"POSTER");
    assert_eq!(image_rows(&env, moss_catalog::OWNER_METADATA).await, 1);
}

/// Inserts a plain `titles_metadata` row (an old per-episode link row or
/// its parents) and returns its id.
async fn old_title_row(
    env: &moss_catalog::testing::Env,
    id: &str,
    kind: &str,
    provider_id: &str,
    parent_id: Option<&str>,
) {
    env.db
        .db()
        .query(
            "INSERT INTO titles_metadata (id, kind, provider, provider_id, parent_id, title, \
             fetched_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(kind.to_string())
        .bind("tmdb".to_string())
        .bind(provider_id.to_string())
        .bind(parent_id.map(str::to_string))
        .bind(id.to_string())
        .bind(fixed_now().0)
        .execute(env.db.db())
        .await
        .expect("title row");
}

#[tokio::test]
async fn storing_a_guide_deletes_the_old_episode_rows_and_their_files() {
    let env = moss_catalog::testing::env().await;
    let server = MediaServer::start().await;
    let shows = moss_catalog::testing::show_library(&env.store).await;
    let series = moss_catalog::testing::series(&env.store, &shows, "Shared", 2020).await;
    let season = moss_catalog::testing::season(&env.store, &series, 1).await;
    let episode = moss_catalog::testing::episode(&env.store, &season, 1, "Pilot").await;
    moss_catalog::testing::episode_file(
        &env.store,
        &shows,
        &episode,
        &format!("{}/s01e01.mkv", series.id),
    )
    .await;

    // The old shape: the series links its title row, and the episode links a
    // per-episode row (under a season row) that holds the still. No guide.
    old_title_row(&env, "t-series", moss_catalog::TITLE_SERIES, "55", None).await;
    old_title_row(
        &env,
        "t-s1",
        moss_catalog::TITLE_SEASON,
        "55/s1",
        Some("t-series"),
    )
    .await;
    old_title_row(
        &env,
        "t-s1e1",
        moss_catalog::TITLE_EPISODE,
        "55/s1e1",
        Some("t-s1"),
    )
    .await;
    for (table, row, metadata) in [
        ("series", series.id.as_str(), "t-series"),
        ("episodes", episode.id.as_str(), "t-s1e1"),
    ] {
        env.db
            .db()
            .query(&format!("UPDATE {table} SET metadata_id = ? WHERE id = ?"))
            .bind(metadata.to_string())
            .bind(row.to_string())
            .execute(env.db.db())
            .await
            .expect("link");
    }
    let old_still = "images/t-s1e1/still.jpg";
    env.write_file(old_still, b"OLD");
    moss_catalog::testing::insert_image(
        &env.db,
        moss_catalog::OWNER_METADATA,
        "t-s1e1",
        moss_catalog::IMAGE_STILL,
        old_still,
    )
    .await;
    assert!(episode_link(&env, &episode.id).await.as_deref() == Some("t-s1e1"));

    let service = env_service(&env, shared_series_provider(&server));
    let (_, error) = service.refresh_series(&series.id, &token()).await;
    assert!(error.is_none(), "refresh: {error:?}");

    let guide = episode_link(&env, &episode.id)
        .await
        .expect("the episode links a row");
    let on_guide = moss_catalog::testing::count(
        &env.db,
        "SELECT COUNT(*) AS n FROM titles_metadata WHERE id = ? AND provider = ?",
        &[guide.clone().into(), "tmdb:guide".into()],
    )
    .await;
    assert_eq!(on_guide, 1, "the episode is relinked to its guide row");
    let old_rows = moss_catalog::testing::count(
        &env.db,
        "SELECT COUNT(*) AS n FROM titles_metadata WHERE kind = ? AND provider NOT LIKE '%:guide'",
        &[moss_catalog::TITLE_EPISODE.into()],
    )
    .await;
    assert_eq!(old_rows, 0, "the old episode row is deleted");
    let old_images = moss_catalog::testing::count(
        &env.db,
        "SELECT COUNT(*) AS n FROM images WHERE owner_id = ?",
        &["t-s1e1".into()],
    )
    .await;
    assert_eq!(old_images, 0, "the old still's image row is deleted");
    assert!(
        !env.data_dir.join(old_still).exists(),
        "the old still's file is deleted"
    );
    let reply = env
        .get(&format!("/images/episodes/{}/thumb", episode.id))
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, b"POSTER", "the guide still serves");
}

// --- art of a requested title ---------------------------------------------

/// A TMDB provider whose "Dune" (id 1) has a poster, backdrop and logo on
/// the media server.
fn dune_art_provider(server: &MediaServer) -> ScriptedProvider {
    let mut provider = dune_provider(server);
    let info = provider.infos.get_mut("1").expect("dune");
    let image = |path: &str| {
        vec![ImageRef {
            url: format!("{}/{path}", server.url),
            ..ImageRef::default()
        }]
    };
    info.backdrops = image("backdrop");
    info.logos = image("png");
    provider
}

#[tokio::test]
async fn requested_title_art_is_stored_on_its_metadata_row_once() {
    use crate::acquisition::requests::Titles;
    let env = moss_catalog::testing::env().await;
    let server = MediaServer::start().await;
    let provider = Arc::new(dune_art_provider(&server));
    let service = Service::new(
        Arc::clone(&env.store) as Arc<dyn MetadataStore>,
        vec![Arc::clone(&provider) as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: env.data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    // A search hit: not detailed, in no library.
    let mut hit = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_MOVIE.into(),
        provider: "tmdb".into(),
        provider_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        ..moss_catalog::TitleMetadata::default()
    };
    env.store
        .upsert_title_metadata(&mut hit)
        .await
        .expect("hit");

    service
        .store_title_art(&hit.id, &token())
        .await
        .expect("art");
    assert_eq!(server.hits(), 3, "poster, backdrop and logo");
    assert_eq!(provider.fetches(), ["1"]);
    let kinds = env
        .store
        .metadata_image_kinds(
            &[hit.id.as_str()],
            &crate::acquisition::requests::REQUEST_ART,
        )
        .await
        .expect("kinds");
    assert_eq!(
        kinds.get(&hit.id).map(Vec::as_slice),
        Some(["backdrop".to_string(), "logo".into(), "poster".into()].as_slice())
    );
    assert!(
        env.store
            .get_title_metadata(&hit.id)
            .await
            .unwrap()
            .detailed,
        "the same answer stores the details"
    );

    // Stored art asks no provider and downloads nothing.
    service
        .store_title_art(&hit.id, &token())
        .await
        .expect("again");
    assert_eq!(server.hits(), 3);
    assert_eq!(provider.fetches(), ["1"]);

    // Approval adds the title to a library and refreshes it: the library
    // row shows the same files and nothing is downloaded again.
    let films = moss_catalog::testing::library(&env.store).await;
    let (added, _) = env
        .store
        .add_to_library(&hit.id, &films.id)
        .await
        .expect("add")
        .expect("a row");
    refresh_ok(&service, &added.id).await;
    assert_eq!(
        server.hits(),
        3,
        "the library refresh reuses the request's art"
    );
    assert_eq!(image_rows(&env, moss_catalog::OWNER_METADATA).await, 3);
    assert_eq!(image_rows(&env, moss_catalog::OWNER_MOVIE).await, 0);
    let reply = env
        .get(&format!("/images/movies/{}/backdrop", added.id))
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, b"BACKDROP");
}

#[tokio::test]
async fn requested_title_art_failure_leaves_it_absent() {
    let env = moss_catalog::testing::env().await;
    let server = MediaServer::start().await;
    let mut provider = dune_art_provider(&server);
    provider.infos.get_mut("1").unwrap().posters = vec![ImageRef {
        url: format!("{}/missing", server.url),
        ..ImageRef::default()
    }];
    let service = env_service(&env, provider);
    let mut hit = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_MOVIE.into(),
        provider: "tmdb".into(),
        provider_id: "1".into(),
        title: "Dune".into(),
        ..moss_catalog::TitleMetadata::default()
    };
    env.store.upsert_title_metadata(&mut hit).await.unwrap();
    service
        .store_title_art(&hit.id, &token())
        .await
        .expect("a failed download is logged, not returned");
    let kinds = env
        .store
        .metadata_image_kinds(
            &[hit.id.as_str()],
            &crate::acquisition::requests::REQUEST_ART,
        )
        .await
        .unwrap();
    assert_eq!(
        kinds.get(&hit.id).map(Vec::as_slice),
        Some(["backdrop".to_string(), "logo".into()].as_slice())
    );
    // A title the provider cannot describe is an error for the task to log.
    let service = env_service(&env, ScriptedProvider::new("tmdb"));
    let mut other = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_MOVIE.into(),
        provider: "tmdb".into(),
        provider_id: "2".into(),
        title: "Other".into(),
        ..moss_catalog::TitleMetadata::default()
    };
    env.store.upsert_title_metadata(&mut other).await.unwrap();
    assert!(service.store_title_art(&other.id, &token()).await.is_err());
}
