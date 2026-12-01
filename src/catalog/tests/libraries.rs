//! `internal/catalog/libraries` tests, ported. The folder import and the kind
//! guess need `admin/fs` (step 8) and are deferred; everything else is here.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::Request;
use http::Method;

use super::super::libraries;
use super::*;
use crate::platform::api;
use crate::platform::db::dbtest;
use crate::server::{add, Level};

/// A `Busy` a test can flip.
struct FakeBusy(AtomicBool);

impl libraries::Busy for FakeBusy {
    fn busy<'a>(
        &'a self,
        _library_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        let busy = self.0.load(Ordering::SeqCst);
        Box::pin(async move { busy })
    }
}

/// Records every id it is asked to invalidate.
struct FakeInvalidator(Mutex<Vec<String>>);

impl libraries::Invalidator for FakeInvalidator {
    fn invalidate<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            self.0
                .lock()
                .expect("invalidator lock")
                .push(id.to_string());
        })
    }
}

/// The library endpoints over a fresh database, with the handler a test builds.
struct LibEnv {
    store: Arc<Store>,
    db: dbtest::TestDb,
    data_dir: std::path::PathBuf,
    _dir: tempfile::TempDir,
    router: axum::routing::Router,
}

async fn lib_env(
    configure: impl FnOnce(libraries::Handler, &std::path::Path) -> libraries::Handler,
) -> LibEnv {
    let (store, db) = store().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    let handler = Arc::new(configure(
        libraries::Handler::new(Arc::clone(&store)),
        &data_dir,
    ));
    let mut mux = api::Mux::new();
    macro_rules! route {
        ($pattern:literal, $method:ident, $level:expr) => {{
            let handler = Arc::clone(&handler);
            add(&mut mux, $pattern, $level, move |request: Request| {
                let handler = Arc::clone(&handler);
                async move {
                    match handler.$method(request).await {
                        Ok(response) => response,
                        Err(failure) => api::write_error(failure),
                    }
                }
            });
        }};
    }
    route!("GET /api/v1/libraries", list, Level::User);
    route!("POST /api/v1/libraries", create, Level::Admin);
    route!("GET /api/v1/libraries/{id}", get, Level::User);
    route!("PATCH /api/v1/libraries/{id}", patch, Level::Admin);
    route!("DELETE /api/v1/libraries/{id}", delete, Level::Admin);
    route!(
        "DELETE /api/v1/admin/series/{id}",
        delete_series,
        Level::Admin
    );
    route!(
        "DELETE /api/v1/admin/movies/{id}",
        delete_movie,
        Level::Admin
    );
    LibEnv {
        store,
        db,
        data_dir,
        _dir: dir,
        router: with_users(mux.router()),
    }
}

impl LibEnv {
    async fn call(&self, method: Method, target: &str, body: Option<serde_json::Value>) -> Reply {
        self.call_raw(
            method,
            target,
            body.map(|value| value.to_string()).as_deref(),
        )
        .await
    }

    async fn call_raw(&self, method: Method, target: &str, body: Option<&str>) -> Reply {
        let mut builder = http::Request::builder()
            .method(method)
            .uri(target)
            .header("X-User", "admin")
            .header("X-Admin", "1");
        if body.is_some() {
            builder = builder.header(http::header::CONTENT_TYPE, "application/json");
        }
        let request = builder
            .body(axum::body::Body::from(body.unwrap_or_default().to_string()))
            .expect("request");
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        Reply {
            status,
            headers,
            body,
        }
    }

    async fn get(&self, target: &str) -> Reply {
        self.call_raw(Method::GET, target, None).await
    }
}

/// A library with one movie and one file, as most of these tests need.
async fn library_with_file(env: &LibEnv) -> (Library, Movie, VideoFile) {
    let library = library_named(&env.store, "Films", KIND_MOVIES).await;
    let movie = super::movie(&env.store, &library, "Film", 0).await;
    let file = file_of(
        &env.store,
        OWNER_MOVIE,
        &movie.id,
        &library,
        "film.mkv",
        false,
    )
    .await;
    (library, movie, file)
}

#[tokio::test]
async fn delete_awaits_the_vod_invalidation() {
    // O27: the invalidation completes before the delete's response, as Go's
    // synchronous `Invalidate` did.
    struct GatedInvalidator {
        started: Arc<tokio::sync::Notify>,
        release: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    }
    impl libraries::Invalidator for GatedInvalidator {
        fn invalidate<'a>(
            &'a self,
            _id: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
            Box::pin(async move {
                self.started.notify_one();
                let release = self.release.lock().expect("release lock").take();
                if let Some(release) = release {
                    let _ = release.await;
                }
            })
        }
    }

    let started = Arc::new(tokio::sync::Notify::new());
    let (release, released) = tokio::sync::oneshot::channel();
    let invalidator = Arc::new(GatedInvalidator {
        started: Arc::clone(&started),
        release: Mutex::new(Some(released)),
    });
    let env = lib_env({
        let invalidator = Arc::clone(&invalidator);
        move |handler, data_dir| {
            handler.with_delete(None, Some(invalidator), &data_dir.to_string_lossy())
        }
    })
    .await;
    let (library, _movie, _file) = library_with_file(&env).await;

    let path = format!("/api/v1/libraries/{}", library.id);
    let call = env.call(Method::DELETE, &path, None);
    tokio::pin!(call);
    // Poll the request while waiting for its invalidation to start: the request
    // must not run to completion first, and the invalidator cannot start
    // without someone polling the request.
    tokio::select! {
        _ = started.notified() => {}
        reply = &mut call => panic!(
            "the delete answered before its vod invalidation: {}",
            reply.status
        ),
        _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {
            panic!("the delete never reached its vod invalidation")
        }
    }
    // It is inside the invalidation now, so the answer cannot be ready.
    let early = tokio::time::timeout(std::time::Duration::from_millis(50), &mut call).await;
    assert!(
        early.is_err(),
        "the delete answered before its vod invalidation finished"
    );
    release.send(()).expect("release the invalidation");
    let reply = call.await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
}

// --- delete ------------------------------------------------------------

#[tokio::test]
async fn delete() {
    let busy = Arc::new(FakeBusy(AtomicBool::new(false)));
    let invalidator = Arc::new(FakeInvalidator(Mutex::new(Vec::new())));
    let env = lib_env({
        let busy = Arc::clone(&busy);
        let invalidator = Arc::clone(&invalidator);
        move |handler, data_dir| {
            handler.with_delete(Some(busy), Some(invalidator), &data_dir.to_string_lossy())
        }
    })
    .await;
    let (library, movie, file) = library_with_file(&env).await;

    let poster = env.data_dir.join("images/poster.jpg");
    let backdrop = env.data_dir.join("images/backdrop.jpg");
    for path in [&poster, &backdrop] {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, b"image").expect("write");
    }
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_POSTER,
        "images/poster.jpg",
    )
    .await;
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_BACKDROP,
        "images/backdrop.jpg",
    )
    .await;
    // An image path that leaves dataDir must not be removed.
    let outside = env
        .data_dir
        .parent()
        .expect("data parent")
        .join("escape.jpg");
    std::fs::write(&outside, b"image").expect("write outside");
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_THUMB,
        "../escape.jpg",
    )
    .await;

    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/libraries/{}", library.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    for path in [&poster, &backdrop] {
        assert!(!path.exists(), "image {} still exists", path.display());
    }
    assert!(outside.exists(), "image outside dataDir was removed");
    assert_eq!(
        *invalidator.0.lock().expect("invalidator lock"),
        vec![file.id.clone()],
        "Invalidate calls"
    );
    assert!(matches!(
        env.store.get_library(&library.id).await,
        Err(Error::NotFound)
    ));
    let _ = busy;
}

#[tokio::test]
async fn delete_unknown() {
    let env = lib_env(|handler, _dir| handler.with_delete(None, None, "/tmp")).await;
    let reply = env
        .call(Method::DELETE, "/api/v1/libraries/nope", None)
        .await;
    assert_eq!(reply.status, 404);
    assert_eq!(reply.error_code(), "not_found");
}

#[tokio::test]
async fn delete_busy() {
    let busy = Arc::new(FakeBusy(AtomicBool::new(true)));
    let env = lib_env(move |handler, _dir| handler.with_delete(Some(busy), None, "/tmp")).await;
    let (library, _, _) = library_with_file(&env).await;
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/libraries/{}", library.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 409, "{}", reply.text());
    assert_eq!(reply.error_code(), "library_busy");
    assert!(env.store.get_library(&library.id).await.is_ok());
}

#[tokio::test]
async fn delete_not_configured() {
    let env = lib_env(|handler, _dir| handler).await;
    let library = library_named(&env.store, "Films", KIND_MOVIES).await;
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/libraries/{}", library.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 501);
    assert_eq!(reply.error_code(), "not_implemented");
}

#[tokio::test]
async fn media_path_stays_inside_root() {
    let root = tempfile::tempdir().expect("root");
    let real_root = std::fs::canonicalize(root.path()).expect("canonicalize root");
    let outside = tempfile::tempdir().expect("outside");
    std::fs::create_dir_all(real_root.join("a")).expect("a");
    std::os::unix::fs::symlink(outside.path(), real_root.join("link")).expect("symlink");
    for rel in ["../x.mkv", "a/../../x.mkv", "/etc/passwd", "", "link/x.mkv"] {
        assert!(
            libraries::media_path(&real_root, rel).is_err(),
            "mediaPath accepted {rel:?}"
        );
    }
    let path = libraries::media_path(&real_root, "a/film.mkv").expect("path");
    assert_eq!(path, real_root.join("a").join("film.mkv"));
}

#[tokio::test]
async fn safe_root() {
    for (root, want) in [
        ("/", false),
        ("", false),
        ("media", false),
        ("/media", true),
        ("/srv/media/", true),
    ] {
        assert_eq!(libraries::safe_root(root), want, "safeRoot({root:?})");
    }
}

#[tokio::test]
async fn remove_media_deletes_tracked_files_and_empty_folders() {
    let root = tempfile::tempdir().expect("root");
    let real_root = std::fs::canonicalize(root.path()).expect("canonicalize root");
    let film = real_root.join("Film (2020)");
    let keep = real_root.join("Other");
    for dir in [&film, &keep] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    let tracked = film.join("film.mkv");
    let extra = keep.join("notes.txt");
    let untracked = keep.join("film2.mkv");
    for path in [&tracked, &extra, &untracked] {
        std::fs::write(path, b"x").expect("write");
    }
    let removed = libraries::remove_media(
        &root.path().to_string_lossy(),
        &[
            "Film (2020)/film.mkv".to_string(),
            "Other/film2.mkv".to_string(),
            "../escape.mkv".to_string(),
            "Missing/gone.mkv".to_string(),
        ],
    );
    assert_eq!(
        (
            removed.files_deleted,
            removed.files_failed,
            removed.directories_removed
        ),
        (2, 1, 1),
        "removeMedia"
    );
    assert!(!tracked.exists(), "tracked file still exists");
    assert!(!film.exists(), "emptied folder still exists");
    assert!(
        extra.exists(),
        "an untracked file in a shared folder was removed"
    );
    assert!(real_root.exists(), "the library root was removed");
}

#[tokio::test]
async fn can_delete_files() {
    assert!(
        libraries::can_delete_files(&tempfile::tempdir().expect("dir").path().to_string_lossy()),
        "a writable folder reported as not deletable"
    );
    assert!(
        !libraries::can_delete_files(
            &tempfile::tempdir()
                .expect("dir")
                .path()
                .join("missing")
                .to_string_lossy()
        ),
        "a missing folder reported as deletable"
    );
    assert!(
        !libraries::can_delete_files("/"),
        "the top of the disk reported as deletable"
    );
    // Root ignores the write bits, so only a normal user can check this.
    if libc_geteuid() != 0 {
        let read_only = tempfile::tempdir().expect("dir");
        std::fs::set_permissions(
            read_only.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o555),
        )
        .expect("chmod");
        let keep = read_only.path().to_path_buf();
        assert!(
            !libraries::can_delete_files(&keep.to_string_lossy()),
            "a read-only folder reported as deletable"
        );
        std::fs::set_permissions(&keep, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .expect("chmod back");
    }
}

/// The effective user id, without pulling `libc` in: `/proc/self/status` is not
/// portable, so ask `id -u`.
fn libc_geteuid() -> u32 {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(1)
}

// --- create and patch --------------------------------------------------

async fn new_test_server() -> LibEnv {
    lib_env(|handler, _dir| handler).await
}

fn library(id: &str, name: &str, kind: &str, root: &str, interval: i64) -> Library {
    Library {
        id: id.to_string(),
        name: name.to_string(),
        kind: kind.to_string(),
        root_path: root.to_string(),
        scan_interval_s: interval,
        ..Library::default()
    }
}

#[tokio::test]
async fn create_library_kinds() {
    for (name, kind, status, code) in [
        ("movies", "movies", 201, ""),
        ("shows", "shows", 201, ""),
        ("unknown", "music", 400, "invalid_kind"),
    ] {
        let env = new_test_server().await;
        let root = tempfile::tempdir().expect("root");
        let reply = env
            .call(
                Method::POST,
                "/api/v1/libraries",
                Some(serde_json::json!({
                    "name": "Library",
                    "kind": kind,
                    "root_path": root.path().to_string_lossy(),
                })),
            )
            .await;
        assert_eq!(reply.status, status, "{name}: {}", reply.text());
        if !code.is_empty() {
            assert_eq!(reply.error_code(), code, "{name}");
            continue;
        }
        assert_eq!(reply.json()["kind"], kind);
        let libraries = env.store.list_libraries().await.expect("list");
        assert_eq!(libraries.len(), 1, "{name}");
        assert_eq!(libraries[0].kind, kind);
    }
}

#[tokio::test]
async fn library_json_counts() {
    let env = new_test_server().await;
    let films = library_named(&env.store, "Films", KIND_MOVIES).await;
    let shows = library_named(&env.store, "Shows", KIND_SHOWS).await;
    // films: one matched movie and one live, unprobed file.
    let film = super::movie(&env.store, &films, "Film", 0).await;
    set_match_status(&env.db, &film.id, MATCH_MATCHED).await;
    file_of(&env.store, OWNER_MOVIE, &film.id, &films, "film.mkv", false).await;
    // shows: one series, a season, two episodes and one file.
    let show = super::series(&env.store, &shows, "Show", 0).await;
    let season = super::season(&env.store, &show, 1).await;
    let mut first = None;
    for number in 1..=2 {
        let episode = super::episode(&env.store, &season, number, "Episode").await;
        if number == 1 {
            first = Some(episode);
        }
    }
    file_of(
        &env.store,
        OWNER_EPISODE,
        &first.expect("first episode").id,
        &shows,
        "e1.mkv",
        false,
    )
    .await;

    let reply = env.get("/api/v1/libraries").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let items = reply.json()["items"].clone();
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 2);
    // The list is ordered by name: Films, Shows.
    let film_item = &items[0];
    let counts = &film_item["counts"];
    for (key, want) in [
        ("movies", 1),
        ("files", 1),
        ("unprobed", 1),
        ("unmatched", 0),
    ] {
        assert_eq!(counts[key], want, "films counts[{key}]");
    }
    for key in ["series", "seasons", "episodes"] {
        assert!(
            counts.get(key).is_none(),
            "films counts has {key:?}, want it omitted"
        );
    }
    assert_eq!(film_item["size_bytes"], 100, "films size_bytes");
    let show_item = &items[1];
    let counts = &show_item["counts"];
    for (key, want) in [
        ("series", 1),
        ("seasons", 1),
        ("episodes", 1),
        ("files", 1),
        ("unprobed", 1),
        ("unmatched", 1),
    ] {
        assert_eq!(counts[key], want, "shows counts[{key}]");
    }
    assert!(
        counts.get("movies").is_none(),
        "shows counts has movies, want it omitted"
    );
    assert_eq!(show_item["size_bytes"], 100);

    let reply = env.get(&format!("/api/v1/libraries/{}", shows.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let got = reply.json();
    assert_eq!(got["counts"]["series"], 1);
    assert_eq!(got["counts"]["seasons"], 1);
    assert_eq!(got["counts"]["episodes"], 1);
    assert_eq!(got["size_bytes"], 100);
    let _ = film.id;
}

#[tokio::test]
async fn patch_library_fields() {
    for (name, body, want_name, want_interval) in [
        (
            "name only",
            serde_json::json!({"name": " Cinema "}),
            "Cinema",
            3600,
        ),
        (
            "interval only",
            serde_json::json!({"scan_interval_s": 7200}),
            "Films",
            7200,
        ),
        (
            "both",
            serde_json::json!({"name": " Cinema ", "scan_interval_s": 0}),
            "Cinema",
            0,
        ),
    ] {
        let env = new_test_server().await;
        let lib = library("", "Films", KIND_MOVIES, "/media/films", 3600);
        let mut stored = lib.clone();
        env.store
            .create_library(&mut stored)
            .await
            .expect("library");
        let id = stored.id.clone();

        let reply = env
            .call(
                Method::PATCH,
                &format!("/api/v1/libraries/{id}"),
                Some(body),
            )
            .await;
        assert_eq!(reply.status, 200, "{name}: {}", reply.text());
        let got = reply.json();
        assert_eq!(got["id"], id);
        assert_eq!(got["name"], want_name, "{name}");
        assert_eq!(got["scan_interval_s"], want_interval, "{name}");
        assert_eq!(got["root_path"], "/media/films");
        assert_eq!(got["kind"], KIND_MOVIES);

        let stored = env.store.get_library(&id).await.expect("stored");
        assert_eq!(stored.name, want_name, "{name}");
        assert_eq!(stored.scan_interval_s, want_interval, "{name}");
    }
}

#[tokio::test]
async fn patch_library_rejects_invalid_input() {
    let env = new_test_server().await;
    let mut lib = library("", "Films", KIND_MOVIES, "/media/films", 3600);
    env.store.create_library(&mut lib).await.expect("library");
    let target = format!("/api/v1/libraries/{}", lib.id);

    let cases: Vec<(&str, serde_json::Value, &str)> = vec![
        ("empty patch", serde_json::json!({}), "empty_patch"),
        (
            "unknown field root_path",
            serde_json::json!({"root_path": "/x"}),
            "invalid_json",
        ),
        (
            "unknown field kind",
            serde_json::json!({"kind": "movies"}),
            "invalid_json",
        ),
        (
            "empty name",
            serde_json::json!({"name": "   "}),
            "invalid_name",
        ),
        (
            "long name",
            serde_json::json!({"name": "n".repeat(201)}),
            "invalid_name",
        ),
        (
            "negative interval",
            serde_json::json!({"scan_interval_s": -1}),
            "invalid_scan_interval",
        ),
        (
            "too short interval",
            serde_json::json!({"scan_interval_s": 59}),
            "invalid_scan_interval",
        ),
        (
            "too long interval",
            serde_json::json!({"scan_interval_s": 31536001}),
            "invalid_scan_interval",
        ),
    ];
    for (name, body, code) in cases {
        let reply = env.call(Method::PATCH, &target, Some(body)).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, code),
            "{name}: {}",
            reply.text()
        );
    }
    // Invalid JSON is a client error too.
    let reply = env.call_raw(Method::PATCH, &target, Some("{")).await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_json")
    );

    let reply = env
        .call(
            Method::PATCH,
            "/api/v1/libraries/missing",
            Some(serde_json::json!({"name": "X"})),
        )
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found")
    );

    let stored = env.store.get_library(&lib.id).await.expect("stored");
    assert_eq!(stored.name, "Films");
    assert_eq!(stored.scan_interval_s, 3600);
}

#[tokio::test]
async fn create_library_scan_schedule() {
    for (interval, status, code) in [
        (0, 201, ""),
        (60, 201, ""),
        (31536000, 201, ""),
        (-1, 400, "invalid_scan_interval"),
        (59, 400, "invalid_scan_interval"),
        (31536001, 400, "invalid_scan_interval"),
    ] {
        let env = new_test_server().await;
        let root = tempfile::tempdir().expect("root");
        let reply = env
            .call(
                Method::POST,
                "/api/v1/libraries",
                Some(serde_json::json!({
                    "name": "Films",
                    "kind": "movies",
                    "root_path": root.path().to_string_lossy(),
                    "scan_interval_s": interval,
                })),
            )
            .await;
        assert_eq!(
            reply.status,
            status,
            "interval {interval}: {}",
            reply.text()
        );
        if !code.is_empty() {
            assert_eq!(reply.error_code(), code, "interval {interval}");
            continue;
        }
        assert_eq!(reply.json()["scan_interval_s"], interval);
        let libraries = env.store.list_libraries().await.expect("list");
        assert_eq!(libraries.len(), 1);
        assert_eq!(libraries[0].scan_interval_s, interval);
    }
}

#[tokio::test]
async fn create_library_default_scan_schedule() {
    let env =
        lib_env(|handler, _dir| handler.with_default_scan_schedule(Arc::new(|| "1h".to_string())))
            .await;

    // Omitted takes the default; an explicit 0 still means manual scans.
    let root = tempfile::tempdir().expect("root");
    let reply = env
        .call(
            Method::POST,
            "/api/v1/libraries",
            Some(serde_json::json!({
                "name": "Films",
                "kind": "movies",
                "root_path": root.path().to_string_lossy(),
            })),
        )
        .await;
    assert_eq!(reply.status, 201, "omitted: {}", reply.text());
    assert_eq!(reply.json()["scan_interval_s"], 3600);
    let root = tempfile::tempdir().expect("root");
    let reply = env
        .call(
            Method::POST,
            "/api/v1/libraries",
            Some(serde_json::json!({
                "name": "Shows",
                "kind": "shows",
                "root_path": root.path().to_string_lossy(),
                "scan_interval_s": 0,
            })),
        )
        .await;
    assert_eq!(reply.status, 201, "explicit 0: {}", reply.text());
    assert_eq!(reply.json()["scan_interval_s"], 0);
}

#[tokio::test]
async fn patch_library_lounge_sharing_switch() {
    let env = new_test_server().await;
    let mut lib = library("", "Films", KIND_MOVIES, "/media/films", 3600);
    env.store.create_library(&mut lib).await.expect("library");
    assert!(lib.lounge_sharing, "a new library shares");
    let target = format!("/api/v1/libraries/{}", lib.id);

    let reply = env.get(&target).await;
    assert_eq!(reply.json()["lounge_sharing"], true);
    let reply = env
        .call(
            Method::PATCH,
            &target,
            Some(serde_json::json!({"lounge_sharing": false})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.json()["lounge_sharing"], false);
    assert_eq!(reply.json()["auto_metadata"], true);
    let stored = env.store.get_library(&lib.id).await.expect("stored");
    assert!(!stored.lounge_sharing, "want sharing off");
}

#[tokio::test]
async fn patch_library_auto_metadata_switch() {
    let env = new_test_server().await;
    let mut lib = library("", "Films", KIND_MOVIES, "/media/films", 3600);
    env.store.create_library(&mut lib).await.expect("library");
    let target = format!("/api/v1/libraries/{}", lib.id);

    let reply = env.get(&target).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.json()["auto_metadata"], true, "a new library");
    let reply = env
        .call(
            Method::PATCH,
            &target,
            Some(serde_json::json!({"auto_metadata": false})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let got = reply.json();
    assert_eq!(got["auto_metadata"], false);
    assert_eq!(got["name"], "Films");
    assert_eq!(got["scan_interval_s"], 3600);
    let stored = env.store.get_library(&lib.id).await.expect("stored");
    assert!(!stored.auto_metadata, "want the switch off");

    let reply = env
        .call(
            Method::PATCH,
            &target,
            Some(serde_json::json!({"auto_metadata": true, "name": "Cinema"})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.json()["auto_metadata"], true);
    assert_eq!(reply.json()["name"], "Cinema");

    let reply = env
        .call(
            Method::PATCH,
            &target,
            Some(serde_json::json!({"auto_metadata": "yes"})),
        )
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_json"),
        "a non-boolean switch: {}",
        reply.text()
    );
}

/// O12: Go answered 500 on Postgres for `GET`/`PATCH /api/v1/libraries/{id}`
/// because `catalog.libraryCounts` built its SQL without `db.Rebind`. The Rust
/// port rebinds, so both routes answer on whichever driver `dbtest` selected;
/// run the suite with `KOWNIP_TEST_POSTGRES_DSN` to exercise the Postgres branch.
#[tokio::test]
async fn library_get_and_patch_answer_on_every_driver() {
    let env = new_test_server().await;
    let mut lib = library("", "Films", KIND_MOVIES, "/media/films", 3600);
    env.store.create_library(&mut lib).await.expect("library");
    let target = format!("/api/v1/libraries/{}", lib.id);

    let get = env.get(&target).await;
    assert_eq!(get.status, 200, "GET {}: {}", target, get.text());
    assert_eq!(get.json()["counts"]["movies"], 0);
    let patch = env
        .call(
            Method::PATCH,
            &target,
            Some(serde_json::json!({"name": "Films HD"})),
        )
        .await;
    assert_eq!(patch.status, 200, "PATCH {}: {}", target, patch.text());
    assert_eq!(patch.json()["name"], "Films HD");
}

#[tokio::test]
async fn create_library_with_a_cron_scan_schedule() {
    for (schedule, status, code) in [
        ("0 3 * * *", 201, ""),
        ("@daily", 201, ""),
        ("6h", 201, ""),
        ("manual", 201, ""),
        ("0 3 * *", 400, "invalid_scan_schedule"),
        ("nonsense", 400, "invalid_scan_schedule"),
    ] {
        let env = new_test_server().await;
        let root = tempfile::tempdir().expect("root");
        let reply = env
            .call(
                Method::POST,
                "/api/v1/libraries",
                Some(serde_json::json!({
                    "name": "Films",
                    "kind": "movies",
                    "root_path": root.path().to_string_lossy(),
                    "scan_schedule": schedule,
                })),
            )
            .await;
        assert_eq!(reply.status, status, "{schedule}: {}", reply.text());
        if !code.is_empty() {
            assert_eq!(reply.error_code(), code, "{schedule}");
        }
    }
}

#[tokio::test]
async fn delete_title_routes() {
    let env = lib_env(|handler, data_dir| handler.with_data_dir(&data_dir.to_string_lossy())).await;
    let library = show_library(&env.store).await;
    let ser = series(&env.store, &library, "Show", 2020).await;
    let season = season(&env.store, &ser, 1).await;
    let ep = episode(&env.store, &season, 1, "One").await;
    let file = episode_file(&env.store, &library, &ep, "show-1.mkv").await;
    let still = env.data_dir.join("images/still.jpg");
    std::fs::create_dir_all(still.parent().expect("parent")).expect("mkdir");
    std::fs::write(&still, b"image").expect("write");
    insert_image(
        &env.db,
        OWNER_EPISODE,
        &ep.id,
        IMAGE_STILL,
        "images/still.jpg",
    )
    .await;

    // A live file no longer refuses the delete (the files stay on disk).
    let path = format!("/api/v1/admin/series/{}", ser.id);
    let reply = env.call(Method::DELETE, &path, None).await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(!still.exists(), "the still file stayed");
    assert!(matches!(
        env.store.get_video_file(&file.id).await,
        Err(Error::NotFound)
    ));
    let reply = env.call(Method::DELETE, &path, None).await;
    assert_eq!(reply.status, 404, "body = {}", reply.text());

    let films = library_named(&env.store, "Films", KIND_MOVIES).await;
    let film = movie(&env.store, &films, "Film", 0).await;
    let path = format!("/api/v1/admin/movies/{}", film.id);
    let reply = env.call(Method::DELETE, &path, None).await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    let reply = env.call(Method::DELETE, &path, None).await;
    assert_eq!(reply.status, 404, "body = {}", reply.text());
}

// --- delete a title with its files, and scan exclusions ------------------

/// A library whose root is a temp folder.
async fn temp_library(env: &LibEnv, kind: &str) -> (Library, tempfile::TempDir) {
    let root = tempfile::tempdir().expect("root");
    let mut library = Library {
        name: format!("{kind} on disk"),
        kind: kind.to_string(),
        root_path: root.path().to_string_lossy().into_owned(),
        ..Library::default()
    };
    env.store
        .create_library(&mut library)
        .await
        .expect("library");
    (library, root)
}

/// Writes `rel` below `root`.
fn write(root: &tempfile::TempDir, rel: &str) -> std::path::PathBuf {
    let path = root.path().join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, b"x").expect("write");
    path
}

/// A movie with files `rels`, written to disk and saved as live rows.
async fn movie_on_disk(
    env: &LibEnv,
    library: &Library,
    root: &tempfile::TempDir,
    title: &str,
    rels: &[&str],
) -> (Movie, Vec<VideoFile>) {
    let film = movie(&env.store, library, title, 2020).await;
    let mut files = Vec::new();
    for rel in rels {
        write(root, rel);
        files.push(file(&env.store, library, &film, rel).await);
    }
    (film, files)
}

fn delete_env_handler(
    invalidator: Arc<FakeInvalidator>,
) -> impl FnOnce(libraries::Handler, &std::path::Path) -> libraries::Handler {
    move |handler, data_dir| {
        handler.with_delete(None, Some(invalidator), &data_dir.to_string_lossy())
    }
}

async fn exclusions(env: &LibEnv, library: &Library) -> Vec<String> {
    env.store
        .scan_exclusions(&library.id)
        .await
        .expect("exclusions")
}

#[tokio::test]
async fn delete_movie_with_files_removes_its_folder() {
    let invalidator = Arc::new(FakeInvalidator(Mutex::new(Vec::new())));
    let env = lib_env(delete_env_handler(Arc::clone(&invalidator))).await;
    let (library, root) = temp_library(&env, KIND_MOVIES).await;
    let (film, files) = movie_on_disk(
        &env,
        &library,
        &root,
        "Film",
        &[
            "Film (2020)/Film (2020).mkv",
            "Film (2020)/Extras/trailer.mkv",
        ],
    )
    .await;
    let subtitle = write(&root, "Film (2020)/Film (2020).en.srt");
    let (other, _) =
        movie_on_disk(&env, &library, &root, "Other", &["Other (2021)/Other.mkv"]).await;

    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?delete_files=true", film.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(reply.body.is_empty());
    assert!(
        !root.path().join("Film (2020)").exists(),
        "the folder stayed"
    );
    assert!(!subtitle.exists());
    assert!(root.path().join("Other (2021)/Other.mkv").exists());
    assert!(root.path().exists(), "the library root went");
    assert!(matches!(
        env.store.get_movie(&film.id).await,
        Err(Error::NotFound)
    ));
    for f in &files {
        assert!(matches!(
            env.store.get_video_file(&f.id).await,
            Err(Error::NotFound)
        ));
    }
    env.store.get_movie(&other.id).await.expect("other kept");
    let mut invalidated = invalidator.0.lock().expect("lock").clone();
    invalidated.sort();
    let mut want: Vec<String> = files.iter().map(|f| f.id.clone()).collect();
    want.sort();
    assert_eq!(invalidated, want, "vod invalidations");
    assert!(
        exclusions(&env, &library).await.is_empty(),
        "files went, so no exclusion"
    );
}

#[tokio::test]
async fn delete_series_with_files_removes_its_folder() {
    let env = lib_env(delete_env_handler(Arc::new(FakeInvalidator(Mutex::new(
        Vec::new(),
    )))))
    .await;
    let (library, root) = temp_library(&env, KIND_SHOWS).await;
    let ser = series(&env.store, &library, "Show", 2020).await;
    let mut ids = Vec::new();
    for (n, rel) in [
        (1, "Show/Season 1/Show - S01E01.mkv"),
        (2, "Show/Season 2/Show - S02E01.mkv"),
    ] {
        let season = season(&env.store, &ser, n).await;
        let ep = episode(&env.store, &season, 1, "One").await;
        write(&root, rel);
        ids.push(episode_file(&env.store, &library, &ep, rel).await.id);
    }
    // Another show whose name starts the same is not touched.
    let other = series(&env.store, &library, "Show 2", 2021).await;
    let other_season = season(&env.store, &other, 1).await;
    let other_ep = episode(&env.store, &other_season, 1, "One").await;
    let other_rel = "Show 2/Season 1/Show 2 - S01E01.mkv";
    write(&root, other_rel);
    episode_file(&env.store, &library, &other_ep, other_rel).await;

    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/series/{}?delete_files=true", ser.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(!root.path().join("Show").exists());
    assert!(root.path().join(other_rel).exists());
    assert!(matches!(
        env.store.get_series(&ser.id).await,
        Err(Error::NotFound)
    ));
    for id in &ids {
        assert!(matches!(
            env.store.get_video_file(id).await,
            Err(Error::NotFound)
        ));
    }
    env.store.get_series(&other.id).await.expect("other kept");
}

#[tokio::test]
async fn delete_without_files_keeps_them_and_excludes_the_folder() {
    let env = lib_env(|handler, data_dir| handler.with_data_dir(&data_dir.to_string_lossy())).await;
    let (library, root) = temp_library(&env, KIND_MOVIES).await;
    let (film, files) = movie_on_disk(
        &env,
        &library,
        &root,
        "Film",
        &["Film (2020)/Film (2020).mkv"],
    )
    .await;
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}", film.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(root.path().join("Film (2020)/Film (2020).mkv").exists());
    assert!(matches!(
        env.store.get_video_file(&files[0].id).await,
        Err(Error::NotFound)
    ));
    assert_eq!(
        exclusions(&env, &library).await,
        vec!["Film (2020)".to_string()]
    );
    let title: String = env
        .db
        .query("SELECT title FROM scan_exclusions WHERE library_id = ?")
        .bind(library.id.clone())
        .fetch_one(env.db.db())
        .await
        .expect("row")
        .get("title")
        .expect("title");
    assert_eq!(title, "Film");

    // Loose files in the root: each file is excluded, never the root.
    let (loose, _) = movie_on_disk(&env, &library, &root, "Loose", &["Loose (2019).mkv"]).await;
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?exclude=true", loose.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert_eq!(
        exclusions(&env, &library).await,
        vec!["Film (2020)".to_string(), "Loose (2019).mkv".to_string()]
    );

    // exclude=false: the rows go, nothing is excluded.
    let (kept, _) = movie_on_disk(&env, &library, &root, "Kept", &["Kept/Kept.mkv"]).await;
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?exclude=false", kept.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(matches!(
        env.store.get_movie(&kept.id).await,
        Err(Error::NotFound)
    ));
    assert_eq!(exclusions(&env, &library).await.len(), 2);
    assert!(root.path().join("Kept/Kept.mkv").exists());

    // A folder shared with another title's file: each file is excluded.
    let (a, _) = movie_on_disk(&env, &library, &root, "A", &["Shared/A.mkv"]).await;
    movie_on_disk(&env, &library, &root, "B", &["Shared/B.mkv"]).await;
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}", a.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(exclusions(&env, &library)
        .await
        .contains(&"Shared/A.mkv".to_string()));
    assert!(!exclusions(&env, &library)
        .await
        .contains(&"Shared".to_string()));
}

#[tokio::test]
async fn delete_with_files_refuses_a_read_only_root() {
    if libc_geteuid() == 0 {
        return; // root ignores the write bits
    }
    let env = lib_env(delete_env_handler(Arc::new(FakeInvalidator(Mutex::new(
        Vec::new(),
    )))))
    .await;
    let (library, root) = temp_library(&env, KIND_MOVIES).await;
    let (film, files) = movie_on_disk(
        &env,
        &library,
        &root,
        "Film",
        &["Film (2020)/Film (2020).mkv"],
    )
    .await;
    std::fs::set_permissions(
        root.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o555),
    )
    .expect("chmod");
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?delete_files=true", film.id),
            None,
        )
        .await;
    std::fs::set_permissions(
        root.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("chmod back");
    assert_eq!(reply.status, 403, "body = {}", reply.text());
    assert_eq!(reply.error_code(), "files_not_writable");
    assert!(root.path().join("Film (2020)/Film (2020).mkv").exists());
    env.store.get_movie(&film.id).await.expect("kept");
    let kept = env.store.get_video_file(&files[0].id).await.expect("row");
    assert!(!kept.removed());
    assert!(exclusions(&env, &library).await.is_empty());
}

#[tokio::test]
async fn delete_with_files_never_removes_the_root_or_another_titles_files() {
    let env = lib_env(delete_env_handler(Arc::new(FakeInvalidator(Mutex::new(
        Vec::new(),
    )))))
    .await;
    let (library, root) = temp_library(&env, KIND_MOVIES).await;
    // Loose in the root: the title folder is the root, so each file goes.
    let (loose, _) = movie_on_disk(
        &env,
        &library,
        &root,
        "Loose",
        &["Loose (2019).mkv", "Loose (2019) - 4K.mkv"],
    )
    .await;
    let notes = write(&root, "notes.txt");
    movie_on_disk(
        &env,
        &library,
        &root,
        "Neighbour",
        &["Neighbour (2018).mkv"],
    )
    .await;
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?delete_files=true", loose.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(!root.path().join("Loose (2019).mkv").exists());
    assert!(!root.path().join("Loose (2019) - 4K.mkv").exists());
    assert!(notes.exists());
    assert!(root.path().join("Neighbour (2018).mkv").exists());

    // A folder shared with another title: only the title's file goes.
    let (a, _) = movie_on_disk(&env, &library, &root, "A", &["Shared/A.mkv"]).await;
    movie_on_disk(&env, &library, &root, "B", &["Shared/B.mkv"]).await;
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?delete_files=true", a.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(!root.path().join("Shared/A.mkv").exists());
    assert!(root.path().join("Shared/B.mkv").exists());

    // A video in the folder that moss does not track: the folder stays.
    let (c, _) = movie_on_disk(&env, &library, &root, "C", &["C (2020)/C (2020).mkv"]).await;
    let untracked = write(&root, "C (2020)/.hidden/sample.mkv");
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?delete_files=true", c.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(!root.path().join("C (2020)/C (2020).mkv").exists());
    assert!(untracked.exists(), "an untracked video was deleted");

    // A title folder that is a symlink out of the root: nothing outside goes,
    // the title is kept and the answer says what failed.
    let outside = tempfile::tempdir().expect("outside");
    std::fs::write(outside.path().join("D.mkv"), b"x").expect("write");
    std::os::unix::fs::symlink(outside.path(), root.path().join("D (2020)")).expect("symlink");
    let d = movie(&env.store, &library, "D", 2020).await;
    let d_file = file(&env.store, &library, &d, "D (2020)/D.mkv").await;
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?delete_files=true", d.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 500, "body = {}", reply.text());
    assert_eq!(reply.error_code(), "files_not_deleted");
    let details = &reply.json()["error"]["details"];
    assert_eq!(details["failed"][0]["path"], "D (2020)/D.mkv", "{details}");
    assert!(
        outside.path().join("D.mkv").exists(),
        "a file outside the root went"
    );
    env.store.get_movie(&d.id).await.expect("kept");
    assert!(!env
        .store
        .get_video_file(&d_file.id)
        .await
        .expect("row")
        .removed());
}

#[tokio::test]
async fn delete_with_files_keeps_rows_in_step_with_the_disk_on_a_failure() {
    if libc_geteuid() == 0 {
        return; // root ignores the write bits
    }
    let invalidator = Arc::new(FakeInvalidator(Mutex::new(Vec::new())));
    let env = lib_env(delete_env_handler(Arc::clone(&invalidator))).await;
    let (library, root) = temp_library(&env, KIND_MOVIES).await;
    // Two loose files: one in a read-only folder (it cannot go), one not.
    let (film, files) = movie_on_disk(
        &env,
        &library,
        &root,
        "Film",
        &["Locked/Film.mkv", "Open/Film - 4K.mkv"],
    )
    .await;
    // The folder is the root ("" is the common parent), so files go one by one.
    let locked = root.path().join("Locked");
    std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o555))
        .expect("chmod");
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?delete_files=true", film.id),
            None,
        )
        .await;
    std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .expect("chmod back");
    assert_eq!(reply.status, 500, "body = {}", reply.text());
    assert_eq!(reply.error_code(), "files_not_deleted");
    let details = &reply.json()["error"]["details"];
    assert_eq!(details["failed"][0]["path"], "Locked/Film.mkv", "{details}");
    assert_eq!(
        details["removed_file_ids"][0],
        files[1].id.as_str(),
        "{details}"
    );
    // The title stays; the row of the deleted file is marked removed, the other
    // stays live.
    env.store.get_movie(&film.id).await.expect("kept");
    assert!(!env
        .store
        .get_video_file(&files[0].id)
        .await
        .expect("row")
        .removed());
    assert!(env
        .store
        .get_video_file(&files[1].id)
        .await
        .expect("row")
        .removed());
    assert!(root.path().join("Locked/Film.mkv").exists());
    assert!(!root.path().join("Open/Film - 4K.mkv").exists());
    assert_eq!(
        *invalidator.0.lock().expect("lock"),
        vec![files[1].id.clone()]
    );

    // A retry deletes the rest and the title.
    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/movies/{}?delete_files=true", film.id),
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "body = {}", reply.text());
    assert!(!root.path().join("Locked/Film.mkv").exists());
    assert!(matches!(
        env.store.get_movie(&film.id).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn delete_title_query_and_access() {
    let env = lib_env(|handler, data_dir| handler.with_data_dir(&data_dir.to_string_lossy())).await;
    let library = library_named(&env.store, "Films", KIND_MOVIES).await;
    let film = movie(&env.store, &library, "Film", 2020).await;
    let path = format!("/api/v1/admin/movies/{}?delete_files=yes", film.id);
    let reply = env.call(Method::DELETE, &path, None).await;
    assert_eq!(reply.status, 400, "body = {}", reply.text());
    assert_eq!(reply.error_code(), "invalid_query_string");

    for kind in ["movies", "series"] {
        let request = http::Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/v1/admin/{kind}/{}", film.id))
            .header("X-User", "viewer")
            .body(axum::body::Body::empty())
            .expect("request");
        let response = env.router.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status().as_u16(), 403, "{kind}");
    }
    env.store.get_movie(&film.id).await.expect("kept");
}
