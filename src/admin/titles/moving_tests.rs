//! Title move tests: real folders in temp dirs, the job run by a scheduler.

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::moving::{self, Mover};
use super::store::Store;
use super::*;
use crate::catalog::history;
use crate::catalog::{
    Episode, Library, Movie, Season, Series, VideoFile, KIND_MOVIES, KIND_SHOWS, OWNER_EPISODE,
    OWNER_MOVIE, TITLE_MOVIE, TITLE_SERIES,
};
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};
use moss_platform::tasks::{Job, JobState, Options, Scheduler, Store as TaskStore};

/// Says a library is busy when its id is in the list.
#[derive(Default)]
struct FakeBusy(Mutex<Vec<String>>);

impl crate::catalog::libraries::Busy for FakeBusy {
    fn busy<'a>(
        &'a self,
        library_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        let busy = self.0.lock().unwrap().iter().any(|l| l == library_id);
        Box::pin(async move { busy })
    }
}

/// Counts the files vod was told about.
#[derive(Default)]
struct FakeVod(Mutex<Vec<String>>);

impl crate::catalog::libraries::Invalidator for FakeVod {
    fn invalidate<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        self.0.lock().unwrap().push(id.to_string());
        Box::pin(async {})
    }
}

struct Env {
    app: axum::Router,
    catalog: Arc<crate::catalog::Store>,
    scheduler: Arc<Scheduler>,
    tasks: Arc<TaskStore>,
    busy: Arc<FakeBusy>,
    vod: Arc<FakeVod>,
    db: dbtest::TestDb,
    roots: Vec<tempfile::TempDir>,
    running: Mutex<bool>,
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let catalog = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let tasks = Arc::new(TaskStore::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(Arc::clone(&tasks), Options::default()));
    let vod = Arc::new(FakeVod::default());
    moving::register(
        &scheduler,
        Arc::new(Mover::new(
            Arc::clone(&catalog),
            Some(Arc::clone(&vod) as Arc<dyn crate::catalog::libraries::Invalidator>),
        )),
    )
    .unwrap();
    let busy = Arc::new(FakeBusy::default());
    let mut mux = api::Mux::new();
    Handler::new(Store::new(db.db().clone()))
        .with_catalog(Arc::clone(&catalog))
        .with_busy(Some(
            Arc::clone(&busy) as Arc<dyn crate::catalog::libraries::Busy>
        ))
        .with_moves(Some(Arc::clone(&scheduler)))
        .routes(&mut mux);
    Env {
        app: mux.router(),
        catalog,
        scheduler,
        tasks,
        busy,
        vod,
        db,
        roots: Vec::new(),
        running: Mutex::new(false),
    }
}

async fn patch(env: &Env, uri: &str, body: Value) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(Method::PATCH)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    with_user(
        request.extensions_mut(),
        User {
            id: "u1".into(),
            username: "u".into(),
            display_name: "U".into(),
            is_admin: true,
        },
    );
    let response = env.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

fn code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("")
}

fn field(body: &Value) -> &str {
    body["error"]["details"]["field"].as_str().unwrap_or("")
}

fn write(root: &str, rel: &str) {
    let path = Path::new(root).join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, rel.as_bytes()).unwrap();
}

fn exists(root: &str, rel: &str) -> bool {
    Path::new(root).join(rel).exists()
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Whether a folder with mode 0555 really refuses writes (not as root).
#[cfg(unix)]
fn permissions_hold() -> bool {
    let dir = tempfile::tempdir().unwrap();
    chmod(dir.path(), 0o555);
    let refused = std::fs::write(dir.path().join("x"), b"x").is_err();
    chmod(dir.path(), 0o755);
    refused
}

impl Env {
    async fn library(&mut self, kind: &str) -> Library {
        let root = tempfile::tempdir().unwrap();
        let mut library = Library {
            name: kind.to_string(),
            kind: kind.to_string(),
            root_path: root.path().to_str().unwrap().to_string(),
            ..Library::default()
        };
        self.catalog.create_library(&mut library).await.unwrap();
        self.roots.push(root);
        library
    }

    async fn movie(&self, library: &Library, title: &str) -> Movie {
        let mut movie = Movie {
            library_id: library.id.clone(),
            title: title.into(),
            sort_title: title.into(),
            year: 2020,
            ..Movie::default()
        };
        self.catalog.create_movie(&mut movie).await.unwrap();
        movie
    }

    /// A series with episodes `(season, number)`; answers the episode ids by
    /// `"s.e"`.
    async fn series(
        &self,
        library: &Library,
        episodes: &[(i64, i64)],
    ) -> (Series, std::collections::BTreeMap<String, Episode>) {
        let mut series = Series {
            library_id: library.id.clone(),
            title: "Show".into(),
            sort_title: "Show".into(),
            year: 2020,
            ..Series::default()
        };
        self.catalog.create_series(&mut series).await.unwrap();
        let mut seasons: std::collections::BTreeMap<i64, Season> = Default::default();
        let mut out = std::collections::BTreeMap::new();
        for (s, e) in episodes {
            if !seasons.contains_key(s) {
                let mut season = Season {
                    series_id: series.id.clone(),
                    number: *s,
                    ..Season::default()
                };
                self.catalog.create_season(&mut season).await.unwrap();
                seasons.insert(*s, season);
            }
            let mut episode = Episode {
                season_id: seasons[s].id.clone(),
                series_id: series.id.clone(),
                number: *e,
                title: format!("E{e}"),
                ..Episode::default()
            };
            self.catalog.save_episode(&mut episode).await.unwrap();
            out.insert(format!("{s}.{e}"), episode);
        }
        (series, out)
    }

    /// A file row and the file on disk.
    async fn file(&self, library: &Library, owner_kind: &str, owner_id: &str, rel: &str) -> String {
        write(&library.root_path, rel);
        let mut file = VideoFile {
            owner_kind: owner_kind.to_string(),
            owner_id: owner_id.to_string(),
            library_id: library.id.clone(),
            rel_path: rel.to_string(),
            size: rel.len() as i64,
            mtime: moss_platform::timestamp::Timestamp(1_000),
            version: "v1".to_string(),
            ..VideoFile::default()
        };
        self.catalog
            .save_video_file(&mut file, &mut [])
            .await
            .unwrap();
        file.id
    }

    /// The file row's library and path.
    async fn row(&self, id: &str) -> (String, String) {
        let file = self.catalog.get_video_file(id).await.unwrap();
        (file.library_id, file.rel_path)
    }

    /// Runs the scheduler until job `id` ends.
    async fn finish(&self, id: &str) -> Job {
        // The scheduler starts at the first job and runs to the test's end
        // (it runs once per process).
        if let Ok(mut running) = self.running.lock() {
            if !*running {
                *running = true;
                let scheduler = Arc::clone(&self.scheduler);
                let token = tokio_util::sync::CancellationToken::new();
                tokio::spawn(async move { scheduler.run(token).await });
            }
        }
        let mut job = self.tasks.get_job(id).await.unwrap();
        for _ in 0..400 {
            if matches!(job.state, JobState::Completed | JobState::Failed) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            job = self.tasks.get_job(id).await.unwrap();
        }
        job
    }

    /// Patches, expects 202, runs the job and answers it with its result.
    async fn move_title(&self, uri: &str, body: Value) -> (Job, Value) {
        let (status, started) = patch(self, uri, body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{started}");
        assert_eq!(started["kind"], "title-move");
        let job = self.finish(started["id"].as_str().unwrap()).await;
        let result: Value = job
            .result
            .as_ref()
            .map(|r| serde_json::from_str(r.get()).unwrap())
            .unwrap_or(Value::Null);
        (job, result)
    }

    async fn history(&self, kind: &str, id: &str) -> Vec<history::Record> {
        history::page(self.db.db(), kind, id, None, None, 100)
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.event == history::event::FILE_MOVED)
            .collect()
    }

    async fn title_library(&self, table: &str, id: &str) -> String {
        self.db
            .db()
            .query(&format!("SELECT library_id FROM {table} WHERE id = ?"))
            .bind(id)
            .fetch_one(self.db.db())
            .await
            .unwrap()
            .get("library_id")
            .unwrap()
    }
}

#[tokio::test]
async fn a_movie_moves_within_its_library_with_everything_in_its_folder() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    let movie = env.movie(&films, "Film").await;
    let file = env
        .file(
            &films,
            OWNER_MOVIE,
            &movie.id,
            "Film (2020)/Film (2020).mkv",
        )
        .await;
    let root = films.root_path.clone();
    write(&root, "Film (2020)/Film (2020).en.srt");
    write(&root, "Film (2020)/poster.jpg");
    write(&root, "Film (2020)/movie.nfo");
    write(&root, "Film (2020)/extras/notes.txt");
    let uri = format!("/api/v1/admin/movies/{}/settings", movie.id);

    // The same folder is no move: 200 with the settings.
    let (status, body) = patch(&env, &uri, json!({"path": "/Film (2020)/"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["path"], "Film (2020)");

    let (job, result) = env
        .move_title(&uri, json!({"path": "Films/Film", "monitored": true}))
        .await;
    assert_eq!(job.state, JobState::Completed, "{}", job.error);
    assert_eq!(job.subject.as_deref(), Some("Film (2020)"));
    assert_eq!(result["moved"], 1, "{result}");
    assert_eq!(result["failed"], 0);
    assert_eq!(result["sidecars_moved"], 4, "{result}");
    assert_eq!(result["folder_removed"], true);
    assert_eq!(result["files"][0]["to"], "Films/Film/Film (2020).mkv");
    assert!(exists(&root, "Films/Film/Film (2020).mkv"));
    assert!(exists(&root, "Films/Film/Film (2020).en.srt"));
    assert!(exists(&root, "Films/Film/poster.jpg"));
    assert!(exists(&root, "Films/Film/movie.nfo"));
    assert!(exists(&root, "Films/Film/extras/notes.txt"));
    assert!(!exists(&root, "Film (2020)"), "the old folder is removed");
    assert_eq!(
        env.row(&file).await,
        (films.id.clone(), "Films/Film/Film (2020).mkv".to_string())
    );
    assert_eq!(*env.vod.0.lock().unwrap(), vec![file.clone()]);

    let rows = env.history(TITLE_MOVIE, &movie.id).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].data["old_path"], "Film (2020)/Film (2020).mkv");
    assert_eq!(rows[0].data["new_path"], "Films/Film/Film (2020).mkv");
    assert_eq!(rows[0].data["old_library_id"], films.id.as_str());
    assert_eq!(rows[0].data["new_library_id"], films.id.as_str());
    assert_eq!(rows[0].data["file_id"], file.as_str());

    // The other settings were saved, and the path follows the files.
    let (status, body) = patch(&env, &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["monitored"], true);
    assert_eq!(body["path"], "Films/Film");
}

#[tokio::test]
async fn a_series_moves_to_another_library_of_its_kind() {
    let mut env = env().await;
    let one = env.library(KIND_SHOWS).await;
    let two = env.library(KIND_SHOWS).await;
    let (series, episodes) = env.series(&one, &[(1, 1), (1, 2), (2, 1)]).await;
    let mut ids = Vec::new();
    for (key, rel) in [
        ("1.1", "Show/Season 1/Show S01E01.mkv"),
        ("1.2", "Show/Season 1/Show S01E02.mkv"),
        ("2.1", "Show/Season 2/Show S02E01.mkv"),
    ] {
        ids.push(env.file(&one, OWNER_EPISODE, &episodes[key].id, rel).await);
    }
    write(&one.root_path, "Show/Season 1/Show S01E01.en.srt");
    write(&one.root_path, "Show/tvshow.nfo");
    let uri = format!("/api/v1/admin/series/{}/settings", series.id);

    // The folder stays when only the library changes.
    let (job, result) = env.move_title(&uri, json!({"library_id": two.id})).await;
    assert_eq!(job.state, JobState::Completed, "{}", job.error);
    assert_eq!(job.subject.as_deref(), Some("Show"));
    assert_eq!(result["moved"], 3, "{result}");
    assert_eq!(result["from_library_id"], one.id.as_str());
    assert_eq!(result["to_library_id"], two.id.as_str());
    assert_eq!(result["sidecars_moved"], 2, "{result}");
    for rel in [
        "Show/Season 1/Show S01E01.mkv",
        "Show/Season 1/Show S01E01.en.srt",
        "Show/Season 1/Show S01E02.mkv",
        "Show/Season 2/Show S02E01.mkv",
        "Show/tvshow.nfo",
    ] {
        assert!(exists(&two.root_path, rel), "{rel}");
    }
    assert!(!exists(&one.root_path, "Show"));
    for id in &ids {
        let (library, _) = env.row(id).await;
        assert_eq!(library, two.id);
    }
    assert_eq!(env.title_library("series", &series.id).await, two.id);
    let rows = env.history(TITLE_SERIES, &series.id).await;
    assert_eq!(rows.len(), 3);
    assert!(rows
        .iter()
        .all(|r| r.data["old_library_id"] == one.id.as_str()
            && r.data["new_library_id"] == two.id.as_str()
            && r.episode.is_some()));
}

#[tokio::test]
async fn a_move_to_a_library_of_the_other_kind_or_an_unsafe_folder_is_refused() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    let shows = env.library(KIND_SHOWS).await;
    let movie = env.movie(&films, "Film").await;
    env.file(&films, OWNER_MOVIE, &movie.id, "Film/Film.mkv")
        .await;
    let uri = format!("/api/v1/admin/movies/{}/settings", movie.id);
    let cases = [
        (json!({"library_id": shows.id}), "library_id"),
        (json!({"library_id": "nope"}), "library_id"),
        (json!({"path": "../Out"}), "path"),
        (json!({"path": ""}), "path"),
        (json!({"path": null}), "path"),
        (json!({"path": "Film/Inside"}), "path"),
    ];
    for (body, want) in cases {
        let (status, answer) = patch(&env, &uri, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(code(&answer), "invalid_request", "{body}");
        assert_eq!(field(&answer), want, "{body}");
    }
    // A symbolic link out of the root.
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), Path::new(&films.root_path).join("Link"))
            .unwrap();
        let (status, answer) = patch(&env, &uri, json!({"path": "Link/Film"})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(field(&answer), "path");
    }
    // A folder holding another title's things.
    write(&films.root_path, "Taken/other.txt");
    let (status, answer) = patch(&env, &uri, json!({"path": "Taken", "monitored": true})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(code(&answer), "folder_taken");
    // Nothing moved and nothing changed.
    assert!(exists(&films.root_path, "Film/Film.mkv"));
    let (_, body) = patch(&env, &uri, json!({})).await;
    assert_eq!(body["monitored"], false);
    assert_eq!(body["library_id"], films.id.as_str());
}

#[tokio::test]
async fn a_busy_library_is_409() {
    let mut env = env().await;
    let one = env.library(KIND_MOVIES).await;
    let two = env.library(KIND_MOVIES).await;
    let movie = env.movie(&one, "Film").await;
    env.file(&one, OWNER_MOVIE, &movie.id, "Film/Film.mkv")
        .await;
    let other = env.movie(&one, "Other").await;
    env.file(&one, OWNER_MOVIE, &other.id, "Other/Other.mkv")
        .await;
    let uri = format!("/api/v1/admin/movies/{}/settings", movie.id);

    // A scan of the target library.
    env.busy.0.lock().unwrap().push(two.id.clone());
    let (status, body) = patch(&env, &uri, json!({"library_id": two.id})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "library_busy");
    env.busy.0.lock().unwrap().clear();

    // Another move that is still queued (the scheduler is not running).
    let (status, body) = patch(&env, &uri, json!({"library_id": two.id})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let other_uri = format!("/api/v1/admin/movies/{}/settings", other.id);
    let (status, body) = patch(&env, &other_uri, json!({"path": "Elsewhere"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "library_busy");
    assert!(
        moving::library_moving(&env.tasks, &two.id).await,
        "the target library is busy too"
    );
    assert!(exists(&one.root_path, "Other/Other.mkv"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_read_only_library_is_403() {
    if !permissions_hold() {
        return;
    }
    let mut env = env().await;
    let one = env.library(KIND_MOVIES).await;
    let two = env.library(KIND_MOVIES).await;
    let movie = env.movie(&one, "Film").await;
    env.file(&one, OWNER_MOVIE, &movie.id, "Film/Film.mkv")
        .await;
    let uri = format!("/api/v1/admin/movies/{}/settings", movie.id);
    chmod(Path::new(&two.root_path), 0o555);
    let (status, body) = patch(&env, &uri, json!({"library_id": two.id})).await;
    chmod(Path::new(&two.root_path), 0o755);
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "files_not_writable");
    assert!(exists(&one.root_path, "Film/Film.mkv"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_failure_mid_move_leaves_every_row_matching_the_disk_and_a_retry_finishes() {
    if !permissions_hold() {
        return;
    }
    let mut env = env().await;
    let one = env.library(KIND_SHOWS).await;
    let two = env.library(KIND_SHOWS).await;
    let (series, episodes) = env.series(&one, &[(1, 1), (1, 2), (2, 1)]).await;
    let s1e1 = env
        .file(
            &one,
            OWNER_EPISODE,
            &episodes["1.1"].id,
            "Show/Season 1/E1.mkv",
        )
        .await;
    let s1e2 = env
        .file(
            &one,
            OWNER_EPISODE,
            &episodes["1.2"].id,
            "Show/Season 1/E2.mkv",
        )
        .await;
    let s2e1 = env
        .file(
            &one,
            OWNER_EPISODE,
            &episodes["2.1"].id,
            "Show/Season 2/E1.mkv",
        )
        .await;
    let uri = format!("/api/v1/admin/series/{}/settings", series.id);
    // Files cannot leave Season 2.
    let locked = Path::new(&one.root_path).join("Show/Season 2");
    chmod(&locked, 0o555);
    let (job, result) = env.move_title(&uri, json!({"library_id": two.id})).await;
    chmod(&locked, 0o755);
    assert_eq!(job.state, JobState::Failed);
    assert!(job.error.contains("Show/Season 2/E1.mkv"), "{}", job.error);
    assert_eq!(result["moved"], 2, "{result}");
    assert_eq!(result["failed"], 1);
    assert_eq!(result["files"][2]["result"], "failed");
    // Every row points at a file that is there.
    for id in [&s1e1, &s1e2, &s2e1] {
        let (library, rel) = env.row(id).await;
        let root = if library == one.id {
            &one.root_path
        } else {
            &two.root_path
        };
        assert!(exists(root, &rel), "{library} {rel}");
    }
    assert_eq!(env.row(&s1e1).await.0, two.id);
    assert_eq!(
        env.row(&s2e1).await,
        (one.id.clone(), "Show/Season 2/E1.mkv".into())
    );
    assert_eq!(
        env.title_library("series", &series.id).await,
        one.id,
        "the title stays until every file moved"
    );
    assert_eq!(env.history(TITLE_SERIES, &series.id).await.len(), 2);

    // The same change again moves the rest.
    let (job, result) = env.move_title(&uri, json!({"library_id": two.id})).await;
    assert_eq!(job.state, JobState::Completed, "{}", job.error);
    assert_eq!(result["moved"], 1, "{result}");
    assert_eq!(result["unchanged"], 2, "{result}");
    assert_eq!(
        env.row(&s2e1).await,
        (two.id.clone(), "Show/Season 2/E1.mkv".into())
    );
    assert_eq!(env.title_library("series", &series.id).await, two.id);
    assert!(!exists(&one.root_path, "Show"));
}

#[tokio::test]
async fn loose_files_take_only_their_own_sidecars() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    let movie = env.movie(&films, "Film").await;
    let other = env.movie(&films, "Other").await;
    let file = env.file(&films, OWNER_MOVIE, &movie.id, "Film.mkv").await;
    env.file(&films, OWNER_MOVIE, &other.id, "Other.mkv").await;
    write(&films.root_path, "Film.en.srt");
    write(&films.root_path, "Other.en.srt");
    write(&films.root_path, "folder.jpg");
    let uri = format!("/api/v1/admin/movies/{}/settings", movie.id);
    let (job, result) = env.move_title(&uri, json!({"path": "Film"})).await;
    assert_eq!(job.state, JobState::Completed, "{}", job.error);
    assert_eq!(result["sidecars_moved"], 1, "{result}");
    assert!(exists(&films.root_path, "Film/Film.mkv"));
    assert!(exists(&films.root_path, "Film/Film.en.srt"));
    assert!(exists(&films.root_path, "Other.mkv"));
    assert!(exists(&films.root_path, "Other.en.srt"));
    assert!(exists(&films.root_path, "folder.jpg"));
    assert_eq!(env.row(&file).await.1, "Film/Film.mkv");
}

#[tokio::test]
async fn a_title_with_no_files_changes_library_only() {
    let mut env = env().await;
    let one = env.library(KIND_MOVIES).await;
    let two = env.library(KIND_MOVIES).await;
    let movie = env.movie(&one, "Film").await;
    let uri = format!("/api/v1/admin/movies/{}/settings", movie.id);
    let (status, body) = patch(&env, &uri, json!({"path": "Film"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(field(&body), "path");
    let (job, result) = env.move_title(&uri, json!({"library_id": two.id})).await;
    assert_eq!(job.state, JobState::Completed, "{}", job.error);
    assert_eq!(result["total"], 0);
    assert_eq!(env.title_library("movies", &movie.id).await, two.id);
}

#[test]
fn copy_then_delete_moves_a_file_across_disks() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("a.mkv");
    let to = dir.path().join("b.mkv");
    std::fs::write(&from, b"video").unwrap();
    crate::admin::naming::plan::copy_then_delete(&from, &to).unwrap();
    assert!(!from.exists());
    assert_eq!(std::fs::read(&to).unwrap(), b"video");
    // A taken target is never replaced, and the source stays.
    std::fs::write(&from, b"again").unwrap();
    assert!(crate::admin::naming::plan::copy_then_delete(&from, &to).is_err());
    assert_eq!(std::fs::read(&from).unwrap(), b"again");
    assert_eq!(std::fs::read(&to).unwrap(), b"video");
}
