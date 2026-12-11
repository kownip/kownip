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
use moss_catalog::history;
use moss_catalog::{
    Episode, Library, Movie, Season, Series, VideoFile, KIND_MOVIES, KIND_SHOWS, OWNER_EPISODE,
    OWNER_MOVIE, TITLE_SERIES,
};
use moss_jobs::tasks::{Job, JobState, Options, Scheduler, Store as TaskStore};
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};

/// Says a library is busy when its id is in the list.
#[derive(Default)]
struct FakeBusy(Mutex<Vec<String>>);

impl moss_catalog::libraries::Busy for FakeBusy {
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

impl moss_catalog::libraries::Invalidator for FakeVod {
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
    catalog: Arc<moss_catalog::Store>,
    scheduler: Arc<Scheduler>,
    tasks: Arc<TaskStore>,
    db: dbtest::TestDb,
    roots: Vec<tempfile::TempDir>,
    running: Mutex<bool>,
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let catalog = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let tasks = Arc::new(TaskStore::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(Arc::clone(&tasks), Options::default()));
    let vod = Arc::new(FakeVod::default());
    moving::register(
        &scheduler,
        Arc::new(Mover::new(
            Arc::clone(&catalog),
            Some(Arc::clone(&vod) as Arc<dyn moss_catalog::libraries::Invalidator>),
        )),
    )
    .unwrap();
    let busy = Arc::new(FakeBusy::default());
    let mut mux = api::Mux::new();
    Handler::new(Store::new(db.db().clone()))
        .with_catalog(Arc::clone(&catalog))
        .with_busy(Some(
            Arc::clone(&busy) as Arc<dyn moss_catalog::libraries::Busy>
        ))
        .with_moves(Some(Arc::clone(&scheduler)))
        .routes(&mut mux);
    Env {
        app: mux.router(),
        catalog,
        scheduler,
        tasks,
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

fn write(root: &str, rel: &str) {
    let path = Path::new(root).join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, rel.as_bytes()).unwrap();
}

fn exists(root: &str, rel: &str) -> bool {
    Path::new(root).join(rel).exists()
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
