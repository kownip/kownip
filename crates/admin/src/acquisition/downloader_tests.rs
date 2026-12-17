//! `GET /api/v1/admin/downloader`: the built-in engines joined to the client and grab
//! rows. The Usenet runtime runs against a loopback server; nothing reaches outside.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::downloader::{accounts, usenet_body, Followed};
use super::Handler;
use moss_acquisition::clients::model::{ClientSettings, FastStartFields};
use moss_acquisition::clients::store::Store;
use moss_acquisition::grab::{state as grab_state, GrabRecord, GrabStore};
use moss_download::engine_torrent::{self, EngineOptions};
use moss_download::engine_usenet::{
    ArticleCounts, CacheSnapshot, JobSnapshot, JobState, Level, Pause, Server, ServerConnections,
    ServerSnapshot, ServerState, UsenetRuntime, UsenetSnapshot, Warning,
};
use moss_download::usenet_testkit::{mkv, nzb_of, posted, LoopbackServer};
use moss_download::{GrabSource, Verify};
use moss_platform::api;
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;
use moss_release::Protocol;

const URI: &str = "/api/v1/admin/downloader";
const WITHIN: Duration = Duration::from_secs(30);

struct Env {
    _db: dbtest::TestDb,
    folder: tempfile::TempDir,
    usenet: Arc<UsenetRuntime>,
    store: Store,
    grabs: GrabStore,
    app: axum::Router,
}

async fn env() -> Env {
    let folder = tempfile::tempdir().unwrap();
    let usenet = Arc::new(UsenetRuntime::new(folder.path().to_path_buf()));
    let db = dbtest::open_test_db().await;
    let mut mux = api::Mux::new();
    Handler::new(
        Store::new(db.db().clone()),
        moss_acquisition::quality::Store::new(db.db().clone()),
        moss_acquisition::poll::PollWaker::default(),
    )
    .with_usenet(Arc::clone(&usenet))
    .routes(&mut mux);
    Env {
        store: Store::new(db.db().clone()),
        grabs: GrabStore::new(db.db().clone()),
        app: mux.router(),
        usenet,
        folder,
        _db: db,
    }
}

fn settings(name: &str, kind: &str, host: &str, port: u16, enabled: bool) -> ClientSettings {
    ClientSettings {
        name: name.into(),
        kind: kind.into(),
        host: host.into(),
        port,
        use_tls: false,
        url_base: String::new(),
        username: "u".into(),
        category: "kownip".into(),
        priority: 1,
        enabled,
        remove_completed: true,
        remove_failed: true,
        watch_folder: String::new(),
        completed_folder: String::new(),
        on_demand: false,
        seed_ratio: None,
        seed_minutes: None,
        connections: (kind == "usenet").then_some(4),
        verify: None,
        on_unhealthy: None,
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start: FastStartFields {
            idle_connections: Some(0),
            ..FastStartFields::default()
        },
    }
}

impl Env {
    async fn client(&self, id: &str, s: &ClientSettings) {
        self.store
            .create_client(id, s, &Secret::new("p"), Timestamp(1_700_000_000_000))
            .await
            .unwrap();
    }

    async fn grab(&self, id: &str, client: &str, item: &str, protocol: Protocol) {
        self.grabs
            .insert(&GrabRecord {
                custom_formats: Vec::new(),
                languages: Vec::new(),
                id: id.into(),
                client_id: Some(client.into()),
                client_name: "Client".into(),
                client_item_id: item.into(),
                protocol,
                indexer_id: None,
                release_title: "Release".into(),
                guid: id.into(),
                info_hash: None,
                size: None,
                quality: None,
                target: None,
                state: grab_state::DOWNLOADING.into(),
                message: None,
                created_at: Timestamp(1_700_000_000_000),
                updated_at: Timestamp(1_700_000_000_000),
                request_id: None,
                category: None,
            })
            .await
            .unwrap();
    }

    async fn call(&self, admin: Option<bool>) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(Method::GET)
            .uri(URI)
            .body(Body::empty())
            .unwrap();
        if let Some(is_admin) = admin {
            with_user(
                request.extensions_mut(),
                User {
                    id: "u1".into(),
                    username: "u".into(),
                    display_name: "U".into(),
                    is_admin,
                },
            );
        }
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

    async fn snapshot(&self) -> Value {
        let (status, body) = self.call(Some(true)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// Fires each time a job completes or fails.
    fn settled(&self) -> Arc<tokio::sync::Notify> {
        let settled = Arc::new(tokio::sync::Notify::new());
        let hook = Arc::clone(&settled);
        self.usenet.on_settled(move || hook.notify_one());
        settled
    }
}

fn server(s: &ClientSettings) -> Server {
    Server::of(&s.connection(&Secret::new("p")))
}

#[tokio::test]
async fn only_an_administrator_asks() {
    let env = env().await;
    assert_eq!(env.call(None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(env.call(Some(false)).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn without_an_enabled_built_in_client_both_engines_are_null() {
    let env = env().await;
    assert_eq!(
        env.snapshot().await,
        json!({"usenet": null, "torrent": null})
    );

    // Other kinds of client, and a built-in one that is switched off, do not count.
    env.client(
        "sab",
        &settings("SAB", "sabnzbd", "sab.invalid", 8080, true),
    )
    .await;
    env.client("off", &settings("Off", "usenet", "off.invalid", 563, false))
        .await;
    env.client("t", &settings("T", "torrent", "", 0, false))
        .await;
    assert_eq!(
        env.snapshot().await,
        json!({"usenet": null, "torrent": null})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_usenet_downloader_lists_its_servers_jobs_and_what_it_counted() {
    let data = mkv(16 << 10 << 3);
    let post = posted("adm", "movie.mkv", &data, 1_700_000_000);
    let nntp = LoopbackServer::start(post.articles.clone()).await.unwrap();
    let nzb = nzb_of(&[post]);
    let env = env().await;

    // Two clients of one provider (one server), and a disabled one of another.
    let a = settings("News A", "usenet", "127.0.0.1", nntp.addr().port(), true);
    let mut b = a.clone();
    b.name = "News B".into();
    b.priority = 2;
    let spare = settings("Spare", "usenet", "spare.invalid", 563, false);
    env.client("a", &a).await;
    env.client("b", &b).await;
    env.client("spare", &spare).await;
    env.usenet.sync_providers(vec![server(&a)]).await.unwrap();
    let engine = env.usenet.engine(&server(&a)).await.unwrap();
    let settled = env.settled();

    // Held by a pause, the job waits and asks the server nothing.
    env.usenet.set_pause(Some(Pause::Indefinite));
    let id = engine
        .add(&nzb, "The.Movie.2021", "kownip", false, Verify::Full)
        .unwrap();
    env.grab("grab-1", "a", &id, Protocol::Usenet).await;
    env.usenet.wait_parked(1).await;

    let held = env.snapshot().await;
    assert_eq!(held["torrent"], Value::Null);
    let usenet = &held["usenet"];
    assert_eq!(usenet["paused"], true);
    assert_eq!(usenet["resume_at"], Value::Null);
    assert_eq!(usenet["speed_limit_bytes_per_second"], Value::Null);
    assert_eq!(usenet["rate_history"].as_array().unwrap().len(), 300);
    assert_eq!(usenet["working_folder"], json!(env.folder.path()));
    assert_eq!(usenet["activity"], json!({"streams": 0, "downloads": 0}));
    assert_eq!(usenet["cache"]["used_bytes"], 0);

    let servers = usenet["servers"].as_array().unwrap();
    assert_eq!(servers.len(), 2, "{servers:?}");
    let live = &servers[0];
    assert_eq!(live["key"], json!(server(&a).key()));
    assert_eq!(live["client_ids"], json!(["a", "b"]));
    assert_eq!(live["name"], "News A");
    assert_eq!(live["host"], "127.0.0.1");
    assert_eq!(live["port"], nntp.addr().port());
    assert_eq!(live["tls"], false);
    assert_eq!(live["username"], "u");
    assert_eq!(live["priority"], 1);
    assert_eq!(live["backup"], false);
    assert_eq!(live["state"], "idle");
    assert_eq!(live["connections"]["limit"], 4);
    assert_eq!(
        live["articles"],
        json!({"ok": 0, "missing": 0, "failed": 0})
    );
    assert_eq!(live["error"], Value::Null);
    let off = &servers[1];
    assert_eq!(off["client_ids"], json!(["spare"]));
    assert_eq!(off["name"], "Spare");
    assert_eq!(off["state"], "disabled");
    assert_eq!(
        off["connections"],
        json!({"open": 0, "busy": 0, "connecting": 0, "limit": 4})
    );

    let [job] = usenet["jobs"].as_array().unwrap().as_slice() else {
        panic!("one job: {usenet}")
    };
    assert_eq!(job["id"], json!(id));
    assert_eq!(job["grab_id"], "grab-1");
    assert_eq!(job["client_id"], "a");
    assert_eq!(job["name"], "The.Movie.2021");
    assert_eq!(job["category"], "kownip");
    assert_eq!(job["state"], "waiting");
    assert_eq!(job["step"], "Paused");
    assert_eq!(job["articles"], json!({"done": 0, "missing": 0}));
    assert_eq!(job["finished_at"], Value::Null);
    assert!(
        job["added_at"].as_str().is_some_and(|at| at.ends_with('Z')),
        "{job}"
    );

    // Resumed, it downloads; the server counts the articles and the bytes.
    env.usenet.set_pause(None);
    tokio::time::timeout(WITHIN, settled.notified())
        .await
        .unwrap();
    let done = env.snapshot().await;
    let usenet = &done["usenet"];
    assert_eq!(usenet["paused"], false);
    let job = &usenet["jobs"][0];
    assert_eq!(job["state"], "completed");
    assert_eq!(job["articles"]["done"], 8);
    assert_eq!(job["remaining_bytes"], 0);
    assert_eq!(usenet["remaining_bytes"], 0);
    assert!(job["finished_at"].is_string(), "{job}");
    let bytes: u64 = usenet["rate_history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_u64().unwrap())
        .sum();
    assert_eq!(bytes, data.len() as u64);
    let live = &usenet["servers"][0];
    assert!(live["articles"]["ok"].as_u64().unwrap() >= 8, "{live}");
    assert!(
        live["bytes"].as_u64().unwrap() >= data.len() as u64,
        "{live}"
    );
    assert!(usenet["free_bytes"].as_u64().is_some_and(|free| free > 0));
}

#[tokio::test]
async fn a_timed_pause_and_a_speed_limit_are_reported() {
    let env = env().await;
    env.client("a", &settings("News", "usenet", "127.0.0.1", 9, true))
        .await;
    let at = SystemTime::now() + Duration::from_secs(3600);
    env.usenet.set_pause(Some(Pause::Until(at)));
    env.usenet.set_speed_limit(Some(5_000_000));
    let usenet = &env.snapshot().await["usenet"];
    assert_eq!(usenet["paused"], true);
    let resume = Timestamp::parse_rfc3339(usenet["resume_at"].as_str().unwrap()).unwrap();
    let wanted = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    assert_eq!(resume.0, wanted);
    assert_eq!(usenet["speed_limit_bytes_per_second"], 5_000_000);
}

/// A snapshot as the engine would give it, with one of each kind of thing to map.
fn engine_snapshot(key: &str) -> UsenetSnapshot {
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    UsenetSnapshot {
        paused: false,
        resume_at: None,
        speed_limit_bytes_per_second: None,
        rate_bytes_per_second: 1_000,
        rate_history: vec![0; 300],
        remaining_bytes: 5_000,
        eta_seconds: Some(5),
        working_folder: "/data/usenet".into(),
        free_bytes: None,
        streams: 2,
        downloads: 1,
        cache: CacheSnapshot {
            used_bytes: 1,
            capacity_bytes: 2,
            hits: 3,
            misses: 4,
        },
        servers: vec![ServerSnapshot {
            key: key.into(),
            host: "news.example".into(),
            port: 563,
            tls: true,
            username: "u".into(),
            priority: 0,
            backup: false,
            state: ServerState::Error,
            connections: ServerConnections {
                open: 0,
                busy: 0,
                connecting: 1,
                limit: 8,
            },
            rate_bytes_per_second: 0,
            articles: ArticleCounts {
                ok: 5,
                missing: 6,
                failed: 7,
            },
            bytes: 8,
            error: Some("The server rejected the username or password: 481 no".into()),
            error_at: Some(at),
        }],
        jobs: vec![JobSnapshot {
            id: "j1".into(),
            name: "Job".into(),
            category: "kownip".into(),
            state: JobState::Failed,
            step: None,
            step_percent: None,
            total_bytes: Some(10),
            remaining_bytes: None,
            rate_bytes_per_second: None,
            eta_seconds: None,
            articles_done: 3,
            articles_missing: 1,
            message: Some("Missing articles".into()),
            added_at: at,
            finished_at: Some(at),
        }],
        warnings: vec![
            Warning {
                at,
                level: Level::Error,
                server: Some(key.into()),
                job: None,
                text: "The server rejected the username or password: 481 no".into(),
                repeats: 4,
            },
            Warning {
                at,
                level: Level::Warning,
                server: None,
                job: Some("j1".into()),
                text: "Job: Missing articles".into(),
                repeats: 1,
            },
        ],
    }
}

#[test]
fn the_engine_snapshot_is_shaped_for_the_page() {
    let client = moss_acquisition::clients::store::Stored {
        id: "a".to_string(),
        settings: settings("Primary", "usenet", "news.example", 563, true),
        secret: Secret::new("p"),
        secret_unreadable: false,
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
    };
    let clients = [client];
    let key = "news.example:563:u";
    let accounts = accounts(&clients);
    let grabs = HashMap::from([(
        "j1".to_string(),
        Followed {
            grab_id: "g1".into(),
            client_id: Some("a".into()),
        },
    )]);
    let body = serde_json::to_value(usenet_body(engine_snapshot(key), &accounts, &grabs)).unwrap();

    let server = &body["servers"][0];
    assert_eq!(server["name"], "Primary");
    assert_eq!(server["state"], "error");
    assert_eq!(server["connections"]["connecting"], 1);
    assert_eq!(
        server["articles"],
        json!({"ok": 5, "missing": 6, "failed": 7})
    );
    assert!(server["error"]
        .as_str()
        .unwrap()
        .starts_with("The server rejected"));
    assert!(server["error_at"]
        .as_str()
        .unwrap()
        .starts_with("2023-11-14T22:13:20"));
    assert_eq!(body["activity"], json!({"streams": 2, "downloads": 1}));
    assert_eq!(
        body["cache"],
        json!({"used_bytes": 1, "capacity_bytes": 2, "hits": 3, "misses": 4})
    );
    assert_eq!(body["free_bytes"], Value::Null);

    let job = &body["jobs"][0];
    assert_eq!(job["state"], "failed");
    assert_eq!(job["grab_id"], "g1");
    assert_eq!(job["message"], "Missing articles");
    assert_eq!(job["articles"], json!({"done": 3, "missing": 1}));

    // A warning names its server as the page does, and its job by id.
    let [error, warning] = body["warnings"].as_array().unwrap().as_slice() else {
        panic!("{body}")
    };
    assert_eq!(error["level"], "error");
    assert_eq!(error["server"], "Primary");
    assert_eq!(error["repeats"], 4);
    assert_eq!(warning["level"], "warning");
    assert_eq!(warning["job"], "j1");
    assert_eq!(warning["server"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_torrent_engine_lists_its_torrents_joined_to_their_grabs() {
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    engine_torrent::configure(EngineOptions {
        folder: folder.path().to_path_buf(),
        ..Default::default()
    });
    let env = env().await;
    env.client("t", &settings("Torrents", "torrent", "", 0, true))
        .await;

    // A one-piece torrent with nothing to download it from.
    let mut info = b"d6:lengthi16384e4:name9:movie.mkv12:piece lengthi16384e6:pieces20:".to_vec();
    info.extend_from_slice(&[7; 20]);
    info.push(b'e');
    let mut file = b"d4:info".to_vec();
    file.extend_from_slice(&info);
    file.push(b'e');
    let engine = engine_torrent::engine().await.unwrap();
    let hash = engine
        .add(
            &GrabSource::File {
                file_name: "movie.torrent".into(),
                bytes: file,
            },
            "kownip",
            false,
        )
        .await
        .unwrap();
    env.grab("grab-t", "t", &hash.to_uppercase(), Protocol::Torrent)
        .await;

    let body = env.snapshot().await;
    assert_eq!(body["usenet"], Value::Null);
    let torrent = &body["torrent"];
    assert_eq!(torrent["upload_bytes_per_second"], 0);
    let job = torrent["torrents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(hash))
        .unwrap_or_else(|| panic!("{torrent}"));
    assert_eq!(job["grab_id"], "grab-t");
    assert_eq!(job["client_id"], "t");
    assert_eq!(job["name"], "movie.mkv");
    assert!(
        ["checking", "downloading", "failed"].contains(&job["state"].as_str().unwrap()),
        "{job}"
    );
    assert_eq!(job["total_bytes"], 16384);
    assert_eq!(job["peers"], 0);
    engine.remove(&hash, true).await.unwrap();
}
