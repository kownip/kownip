//! `internal/catalog/libraries` tests, ported. The folder import and the kind
//! guess need `admin/fs` (step 8) and are deferred; everything else is here.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use http::Method;

use super::super::libraries;
use super::*;
use moss_platform::api;
use moss_platform::db::dbtest;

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
    handler.routes(&mut mux);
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
