//! The image download tests: ports of `images_test.go`, over the scripted
//! provider and a local media server.

use std::path::PathBuf;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::fake::{FakeStore, MediaServer, ScriptedProvider};
use super::store::Store as MetadataStore;
use super::*;
use crate::catalog::{self, Image, Movie};

fn fixed_now() -> Timestamp {
    Timestamp(1_767_323_045_000)
}

fn dune() -> Movie {
    Movie {
        id: "m1".to_string(),
        library_id: "lib".to_string(),
        title: "Dune".to_string(),
        year: 2021,
        match_status: catalog::MATCH_UNMATCHED.to_string(),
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
    let poster = images[catalog::IMAGE_POSTER].clone();
    let backdrop = images[catalog::IMAGE_BACKDROP].clone();
    assert_eq!(poster.file_path, "images/m1/poster.jpg");
    assert_eq!(backdrop.file_path, "images/m1/backdrop.jpg");
    assert_eq!(
        poster.source_url,
        format!("{}/poster?api_key=SECRET", setup.server.url)
    );
    assert_eq!(poster.owner_kind, catalog::OWNER_MOVIE);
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
        images_by_kind(&store)[catalog::IMAGE_POSTER].file_path,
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
    let logo = images_by_kind(&store)[catalog::IMAGE_LOGO].clone();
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
    let old = images_by_kind(&setup.store)[catalog::IMAGE_POSTER].clone();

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
        images_by_kind(&setup.store)[catalog::IMAGE_POSTER],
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
        images_by_kind(&setup.store)[catalog::IMAGE_POSTER].file_path,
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
                kind: catalog::IMAGE_POSTER.to_string(),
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
        images_by_kind(&store)[catalog::IMAGE_POSTER].file_path,
        "images/m1/poster.jpg",
        "the stored path should have been re-downloaded inside the data dir"
    );
    assert_eq!(server.hits(), 1);
}
