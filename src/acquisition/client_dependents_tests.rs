//! `stream_sources` seeding, the dependents of a download client, the
//! `dependents` rules of its delete and change, the redownload job, and
//! stopping a provider's Usenet engine.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::client_redownload::{self, Plan, Redownload};
use super::grab::{state as grab_state, GrabRecord, GrabStore};
use super::stream_sources::{self, Dependents, Source};
use super::usenet_health::{Owner, Research};
use crate::acquisition::clients::model::ClientSettings;
use crate::acquisition::clients::store::{Store as ClientStore, Stored};
use crate::catalog::history;
use crate::catalog::{Library, Movie, VideoFile, KIND_MOVIES, OWNER_EPISODE, OWNER_MOVIE};
use crate::download::engine_usenet::{self, Server};
use moss_platform::api;
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};
use moss_platform::secrets::Secret;
use moss_platform::tasks::{JobState, Options, Scheduler, Store as TaskStore, TaskState};
use moss_platform::timestamp::Timestamp;
use moss_release::Protocol;
use moss_vodengine::storage::stream::{self, Marker};

const NOW: i64 = 1_700_000_000_000;
const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

/// Records the searches of the redownload job.
#[derive(Default)]
struct Searches(Mutex<Vec<Owner>>);

#[async_trait::async_trait]
impl Research for Searches {
    async fn search(&self, owner: &Owner) {
        self.0.lock().unwrap().push(owner.clone());
    }
}

struct Env {
    db: dbtest::TestDb,
    catalog: Arc<crate::catalog::Store>,
    clients: ClientStore,
    tasks: Arc<TaskStore>,
    searches: Arc<Searches>,
    redownload: Arc<Redownload>,
    app: axum::Router,
    library: Library,
    root: tempfile::TempDir,
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let catalog = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let root = tempfile::tempdir().unwrap();
    let mut library = Library {
        name: "Films".into(),
        kind: KIND_MOVIES.into(),
        root_path: root.path().to_str().unwrap().into(),
        ..Library::default()
    };
    catalog.create_library(&mut library).await.unwrap();
    let tasks = Arc::new(TaskStore::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(Arc::clone(&tasks), Options::default()));
    let searches = Arc::new(Searches::default());
    let redownload = Arc::new(Redownload::new(
        Arc::clone(&catalog),
        None,
        Some(Arc::clone(&searches) as Arc<dyn Research>),
    ));
    client_redownload::register(&scheduler, Arc::clone(&redownload)).unwrap();
    let mut mux = api::Mux::new();
    crate::admin::acquisition::Handler::new(
        ClientStore::new(db.db().clone()),
        crate::acquisition::quality::Store::new(db.db().clone()),
        crate::acquisition::poll::PollWaker::default(),
    )
    .with_scheduler(scheduler)
    .routes(&mut mux);
    Env {
        clients: ClientStore::new(db.db().clone()),
        redownload,
        catalog,
        tasks,
        searches,
        app: mux.router(),
        library,
        root,
        db,
    }
}

fn settings(name: &str, kind: &str, host: &str, username: &str) -> ClientSettings {
    ClientSettings {
        name: name.into(),
        kind: kind.into(),
        host: host.into(),
        port: 563,
        use_tls: false,
        url_base: String::new(),
        username: username.into(),
        category: "kownip".into(),
        priority: 1,
        enabled: true,
        remove_completed: true,
        remove_failed: true,
        watch_folder: String::new(),
        completed_folder: String::new(),
        on_demand: kind == "usenet" || kind == "torrent",
        seed_ratio: None,
        seed_minutes: None,
        connections: (kind == "usenet").then_some(4),
        verify: None,
        on_unhealthy: None,
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start: Default::default(),
    }
}

/// The JSON body of `settings` for the admin API.
fn body(s: &ClientSettings) -> Value {
    let mut body = json!({
        "name": s.name, "kind": s.kind, "host": s.host, "port": s.port,
        "username": s.username,
    });
    if s.kind == "usenet" {
        body["connections"] = json!(4);
    }
    body
}

impl Env {
    async fn client(&self, id: &str, s: &ClientSettings) -> Stored<ClientSettings> {
        self.clients
            .create_client(id, s, &Secret::new("p"), Timestamp(NOW))
            .await
            .unwrap()
    }

    async fn movie(&self, title: &str, monitored: bool) -> Movie {
        let mut movie = Movie {
            library_id: self.library.id.clone(),
            title: title.into(),
            sort_title: title.into(),
            year: 2021,
            ..Movie::default()
        };
        self.catalog.create_movie(&mut movie).await.unwrap();
        self.db
            .db()
            .query("UPDATE movies SET monitored = ? WHERE id = ?")
            .bind(monitored)
            .bind(movie.id.as_str())
            .execute(self.db.db())
            .await
            .unwrap();
        movie
    }

    /// A catalog file with `marker` (written to disk unless `None`).
    async fn file(
        &self,
        owner_kind: &str,
        owner_id: &str,
        name: &str,
        marker: Option<Marker>,
    ) -> String {
        let rel = format!("{name}{}", stream::MARKER_EXTENSION);
        if let Some(marker) = marker {
            std::fs::write(
                self.root.path().join(&rel),
                serde_json::to_string(&marker).unwrap(),
            )
            .unwrap();
        }
        let mut file = VideoFile {
            owner_kind: owner_kind.into(),
            owner_id: owner_id.into(),
            library_id: self.library.id.clone(),
            rel_path: rel,
            size: 100,
            mtime: Timestamp(1_000),
            version: "v1".into(),
            ..VideoFile::default()
        };
        self.catalog
            .save_video_file(&mut file, &mut [])
            .await
            .unwrap();
        file.id
    }

    async fn sources(&self) -> Vec<(String, String, String)> {
        let rows = self
            .db
            .db()
            .query("SELECT file_id, kind, source_key FROM stream_sources ORDER BY file_id")
            .fetch_all(self.db.db())
            .await
            .unwrap();
        rows.iter()
            .map(|r| {
                (
                    r.get("file_id").unwrap(),
                    r.get("kind").unwrap(),
                    r.get("source_key").unwrap(),
                )
            })
            .collect()
    }

    async fn live(&self, id: &str) -> bool {
        self.catalog
            .get_video_file(id)
            .await
            .is_ok_and(|f| f.removed_at.is_zero())
    }

    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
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
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, value)
    }

    /// The plan of the one redownload job, if one was started.
    async fn plan(&self) -> Option<Plan> {
        let jobs = self.tasks.list_jobs(&[JobState::Queued]).await.unwrap();
        let jobs: Vec<_> = jobs
            .into_iter()
            .filter(|j| j.kind == client_redownload::JOB)
            .collect();
        assert!(jobs.len() <= 1, "{jobs:?}");
        let job = jobs.first()?;
        let tasks = self
            .tasks
            .job_tasks(&job.id, TaskState::Pending, 0)
            .await
            .unwrap();
        assert_eq!(tasks.len(), 1);
        Some(serde_json::from_value(tasks[0].payload.clone().unwrap()).unwrap())
    }
}

fn usenet_marker(server: &str, name: &str) -> Marker {
    Marker::Usenet {
        server: server.into(),
        layout: "AAAA".into(),
        size: 10,
        name: name.into(),
        job: None,
    }
}

fn torrent_marker(name: &str) -> Marker {
    Marker::Torrent {
        hash: HASH.into(),
        file: 0,
        size: 10,
        name: name.into(),
    }
}

fn key(s: &ClientSettings) -> String {
    Server::of(&s.connection(&Secret::new("p"))).key()
}

fn code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("")
}

// ---- seeding ----

#[tokio::test]
async fn seeding_reads_each_marker_once_and_drops_gone_files() {
    let env = env().await;
    let a = env
        .file(
            OWNER_MOVIE,
            "m1",
            "a",
            Some(usenet_marker("news:563:u", "a.mkv")),
        )
        .await;
    let b = env
        .file(OWNER_MOVIE, "m2", "b", Some(torrent_marker("b.mkv")))
        .await;
    // No marker on disk: no row, tried again next time.
    let c = env.file(OWNER_MOVIE, "m3", "c", None).await;

    assert_eq!(stream_sources::seed(env.db.db(), NOW).await.unwrap(), 2);
    let mut want = vec![
        (a.clone(), "usenet".to_string(), "news:563:u".to_string()),
        (b.clone(), "torrent".to_string(), HASH.to_string()),
    ];
    want.sort();
    assert_eq!(env.sources().await, want);

    // Seeded rows are not read again.
    std::fs::write(
        env.root
            .path()
            .join(format!("a{}", stream::MARKER_EXTENSION)),
        "not json",
    )
    .unwrap();
    assert_eq!(stream_sources::seed(env.db.db(), NOW).await.unwrap(), 0);
    assert_eq!(env.sources().await, want);

    // The marker shows up later: seeded then.
    std::fs::write(
        env.root
            .path()
            .join(format!("c{}", stream::MARKER_EXTENSION)),
        serde_json::to_string(&usenet_marker("news:563:u", "c.mkv")).unwrap(),
    )
    .unwrap();
    assert_eq!(stream_sources::seed(env.db.db(), NOW).await.unwrap(), 1);

    // A file that left the catalog loses its row.
    env.catalog
        .mark_file_removed(&b, Timestamp(NOW))
        .await
        .unwrap();
    stream_sources::seed(env.db.db(), NOW).await.unwrap();
    let ids: Vec<String> = env.sources().await.into_iter().map(|r| r.0).collect();
    let mut want = vec![a, c];
    want.sort();
    assert_eq!(ids, want);
}

#[tokio::test]
async fn the_health_seed_seeds_stream_sources_too() {
    let env = env().await;
    let a = env
        .file(OWNER_MOVIE, "m1", "a", Some(torrent_marker("a.mkv")))
        .await;
    super::usenet_health::UsenetHealth::new(
        env.db.db().clone(),
        Arc::new(crate::catalog::Store::new(env.db.db().clone())),
        None,
        &moss_platform::background::Background::new(),
    )
    .seed(NOW)
    .await
    .unwrap();
    assert_eq!(
        env.sources().await,
        vec![(a, "torrent".into(), HASH.into())]
    );
}

// ---- dependents ----

#[tokio::test]
async fn dependents_count_the_files_of_a_gone_source() {
    let env = env().await;
    let a = settings("A", "usenet", "news.example", "u");
    let b = settings("B", "usenet", "other.example", "u");
    let sab = settings("S", "sabnzbd", "sab.lan", "");
    let clients = vec![
        env.client("a", &a).await,
        env.client("b", &b).await,
        env.client("s", &sab).await,
    ];
    env.file(
        OWNER_MOVIE,
        "m1",
        "m1-1",
        Some(usenet_marker(&key(&a), "1.mkv")),
    )
    .await;
    env.file(
        OWNER_MOVIE,
        "m1",
        "m1-2",
        Some(usenet_marker(&key(&a), "2.mkv")),
    )
    .await;
    env.file(
        OWNER_EPISODE,
        "e1",
        "e1",
        Some(usenet_marker(&key(&a), "3.mkv")),
    )
    .await;
    env.file(
        OWNER_EPISODE,
        "e2",
        "e2",
        Some(usenet_marker(&key(&a), "4.mkv")),
    )
    .await;
    env.file(
        OWNER_MOVIE,
        "m2",
        "m2",
        Some(usenet_marker(&key(&b), "5.mkv")),
    )
    .await;
    GrabStore::new(env.db.db().clone())
        .insert(&grab("g1", "a", grab_state::DOWNLOADING))
        .await
        .unwrap();
    GrabStore::new(env.db.db().clone())
        .insert(&grab("g2", "a", grab_state::IMPORTED))
        .await
        .unwrap();

    // Delete: A's provider goes.
    let gone = stream_sources::gone_on_delete(&clients, "a");
    assert_eq!(gone, Some(Source::Usenet(key(&a))));
    let counts = stream_sources::dependents(env.db.db(), "a", gone.as_ref(), NOW)
        .await
        .unwrap();
    assert_eq!(
        counts,
        Dependents {
            files: 4,
            episodes: 2,
            movies: 1,
            open_grabs: 1
        }
    );

    // Key change: A moves to another user name.
    let mut after = clients[0].clone();
    after.settings.username = "v".into();
    let gone = stream_sources::gone_on_update(&clients, "a", &after);
    assert_eq!(gone, Some(Source::Usenet(key(&a))));
    // A change that keeps the key (name, connections) takes nothing.
    let mut same = clients[0].clone();
    same.settings.name = "A2".into();
    same.settings.connections = Some(20);
    assert_eq!(stream_sources::gone_on_update(&clients, "a", &same), None);

    // A non-built-in client takes nothing, not even open grabs.
    assert_eq!(stream_sources::gone_on_delete(&clients, "s"), None);
    let none = stream_sources::dependents(env.db.db(), "s", None, NOW)
        .await
        .unwrap();
    assert_eq!(none, Dependents::default());
}

#[tokio::test]
async fn a_shared_provider_has_no_dependents() {
    let env = env().await;
    let a = settings("A", "usenet", "news.example", "u");
    let twin = settings("Twin", "usenet", "news.example", "u");
    let clients = vec![env.client("a", &a).await, env.client("t", &twin).await];
    env.file(
        OWNER_MOVIE,
        "m1",
        "m1",
        Some(usenet_marker(&key(&a), "1.mkv")),
    )
    .await;
    assert_eq!(stream_sources::gone_on_delete(&clients, "a"), None);
    let mut moved = clients[0].clone();
    moved.settings.host = "elsewhere.example".into();
    assert_eq!(stream_sources::gone_on_update(&clients, "a", &moved), None);
}

#[tokio::test]
async fn the_only_torrent_client_takes_every_torrent_file() {
    let env = env().await;
    let t = settings("T", "torrent", "", "");
    let clients = vec![env.client("t", &t).await];
    env.file(OWNER_MOVIE, "m1", "m1", Some(torrent_marker("1.mkv")))
        .await;
    env.file(
        OWNER_MOVIE,
        "m2",
        "m2",
        Some(usenet_marker("news:563:u", "2.mkv")),
    )
    .await;
    let gone = stream_sources::gone_on_delete(&clients, "t");
    assert_eq!(gone, Some(Source::Torrent));
    let counts = stream_sources::dependents(env.db.db(), "t", gone.as_ref(), NOW)
        .await
        .unwrap();
    assert_eq!(counts.files, 1);
    assert_eq!(counts.movies, 1);
}

fn grab(id: &str, client: &str, state: &str) -> GrabRecord {
    GrabRecord {
        custom_formats: Vec::new(),
        languages: Vec::new(),
        id: id.into(),
        client_id: Some(client.into()),
        client_name: "A".into(),
        client_item_id: id.into(),
        protocol: Protocol::Usenet,
        indexer_id: None,
        release_title: "Release".into(),
        guid: id.into(),
        info_hash: None,
        size: None,
        quality: None,
        target: None,
        state: state.into(),
        message: None,
        created_at: Timestamp(NOW),
        updated_at: Timestamp(NOW),
        request_id: None,
    }
}

// ---- the admin routes ----

#[tokio::test]
async fn the_dependents_route_answers_the_counts() {
    let env = env().await;
    let a = settings("A", "usenet", "news.example", "u");
    env.client("a", &a).await;
    env.file(
        OWNER_MOVIE,
        "m1",
        "m1",
        Some(usenet_marker(&key(&a), "1.mkv")),
    )
    .await;
    let (status, body) = env
        .call(
            Method::GET,
            "/api/v1/admin/download-clients/a/dependents",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"files": 1, "episodes": 0, "movies": 1, "open_grabs": 0})
    );
    let (status, body) = env
        .call(
            Method::GET,
            "/api/v1/admin/download-clients/nope/dependents",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn deleting_a_client_with_dependents_needs_a_choice() {
    let env = env().await;
    let a = settings("A", "usenet", "news.example", "u");
    env.client("a", &a).await;
    let file = env
        .file(
            OWNER_MOVIE,
            "m1",
            "m1",
            Some(usenet_marker(&key(&a), "1.mkv")),
        )
        .await;
    let uri = "/api/v1/admin/download-clients/a";

    let (status, body) = env.call(Method::DELETE, uri, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "client_has_dependents");
    assert_eq!(
        body["error"]["details"],
        json!({"files": 1, "episodes": 0, "movies": 1, "open_grabs": 0})
    );
    assert!(env.clients.get_client("a").await.is_ok());

    let (status, body) = env
        .call(Method::DELETE, &format!("{uri}?dependents=later"), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "invalid_dependents");

    // keep: the client goes, the file stays, no job.
    let (status, body) = env
        .call(Method::DELETE, &format!("{uri}?dependents=keep"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(env.clients.get_client("a").await.is_err());
    assert!(env.live(&file).await);
    assert_eq!(env.plan().await, None);
}

#[tokio::test]
async fn a_client_without_dependents_deletes_without_a_choice() {
    let env = env().await;
    env.client("s", &settings("S", "sabnzbd", "sab.lan", ""))
        .await;
    let (status, body) = env
        .call(Method::DELETE, "/api/v1/admin/download-clients/s", None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[tokio::test]
async fn redownload_removes_the_files_writes_history_and_searches() {
    let env = env().await;
    let a = settings("A", "usenet", "news.example", "u");
    env.client("a", &a).await;
    let watched = env.movie("Watched", true).await;
    let ignored = env.movie("Ignored", false).await;
    let one = env
        .file(
            OWNER_MOVIE,
            &watched.id,
            "w1",
            Some(usenet_marker(&key(&a), "1.mkv")),
        )
        .await;
    let two = env
        .file(
            OWNER_MOVIE,
            &watched.id,
            "w2",
            Some(usenet_marker(&key(&a), "2.mkv")),
        )
        .await;
    let three = env
        .file(
            OWNER_MOVIE,
            &ignored.id,
            "i1",
            Some(usenet_marker(&key(&a), "3.mkv")),
        )
        .await;

    let (status, body) = env
        .call(
            Method::DELETE,
            "/api/v1/admin/download-clients/a?dependents=redownload",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(env.clients.get_client("a").await.is_err());
    // The job got the files listed before the delete.
    let plan = env.plan().await.expect("a redownload job");
    let mut want = vec![one.clone(), two.clone(), three.clone()];
    want.sort();
    assert_eq!(
        plan,
        Plan {
            client_id: "a".into(),
            files: want
        }
    );

    let report = env.redownload.run(&plan).await.unwrap();
    assert_eq!(
        (report.files, report.removed, report.failed, report.searched),
        (3, 3, 0, 1)
    );
    for id in [&one, &two, &three] {
        assert!(!env.live(id).await, "{id}");
    }
    assert!(!env
        .root
        .path()
        .join(format!("w1{}", stream::MARKER_EXTENSION))
        .exists());
    assert!(env.sources().await.is_empty());
    // One search for the monitored film; none for the other.
    assert_eq!(
        *env.searches.0.lock().unwrap(),
        vec![Owner::Movie(watched.id.clone())]
    );
    // One history event per file.
    let events = history::page(env.db.db(), "movie", &watched.id, None, None, 100)
        .await
        .unwrap();
    let removed: Vec<_> = events
        .iter()
        .filter(|r| r.event == history::event::SOURCE_REMOVED)
        .collect();
    assert_eq!(removed.len(), 2);
    assert_eq!(removed[0].data["removed"], true);
    // No blocklist: the release was fine.
    assert!(super::blocklist::Blocklist::new(env.db.db().clone())
        .list()
        .await
        .unwrap()
        .is_empty());

    // A second run finds nothing live and does nothing.
    let again = env.redownload.run(&plan).await.unwrap();
    assert_eq!((again.removed, again.searched), (0, 0));
}

#[tokio::test]
async fn a_key_change_needs_a_choice_and_other_changes_do_not() {
    let env = env().await;
    let a = settings("A", "usenet", "news.example", "u");
    env.client("a", &a).await;
    let file = env
        .file(
            OWNER_MOVIE,
            "m1",
            "m1",
            Some(usenet_marker(&key(&a), "1.mkv")),
        )
        .await;
    let uri = "/api/v1/admin/download-clients/a";

    // Name and connections: same provider, no choice needed.
    let mut renamed = body(&a);
    renamed["name"] = json!("A2");
    renamed["connections"] = json!(20);
    let (status, answer) = env.call(Method::PUT, uri, Some(renamed)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    // Another host: the provider goes.
    let mut moved = body(&a);
    moved["host"] = json!("elsewhere.example");
    let (status, answer) = env.call(Method::PUT, uri, Some(moved.clone())).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(code(&answer), "client_has_dependents");
    assert_eq!(answer["error"]["details"]["files"], 1);
    assert_eq!(
        env.clients.get_client("a").await.unwrap().settings.host,
        "news.example"
    );

    let (status, answer) = env
        .call(
            Method::PUT,
            &format!("{uri}?dependents=redownload"),
            Some(moved),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["host"], "elsewhere.example");
    assert_eq!(env.plan().await.map(|p| p.files), Some(vec![file]));
}

// ---- the engine ----

#[tokio::test]
async fn deleting_the_last_client_of_a_provider_stops_its_engine() {
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    engine_usenet::configure(folder.path().to_path_buf());
    let env = env().await;
    let a = settings("A", "usenet", "stop-test.example", "u");
    let twin = settings("Twin", "usenet", "stop-test.example", "u");
    env.client("a", &a).await;
    env.client("t", &twin).await;
    let server = Server::of(&a.connection(&Secret::new("p")));
    engine_usenet::engine(&server).await.unwrap();
    assert!(engine_usenet::running(&server.key()).await.is_some());

    // Another client has the provider: the engine keeps running.
    let (status, body) = env
        .call(Method::DELETE, "/api/v1/admin/download-clients/a", None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(engine_usenet::running(&server.key()).await.is_some());

    // The last one goes: the engine stops.
    let (status, body) = env
        .call(Method::DELETE, "/api/v1/admin/download-clients/t", None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(engine_usenet::running(&server.key()).await.is_none());
    assert!(!engine_usenet::stop(&server.key()).await);
}
