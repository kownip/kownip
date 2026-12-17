//! The downloader settings and pause routes: what they store, what they
//! refuse, who may call them, and that a change reaches a running engine.
//! Hosts end in `.invalid`, so no provider is ever reached.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::downloader_tests::{server, settings};
use super::Handler;
use moss_acquisition::clients::downloader::Pause;
use moss_acquisition::clients::store::Store;
use moss_acquisition::usenet_health::sync_runtime;
use moss_download::engine_usenet::{Pause as EnginePause, UsenetEngine, UsenetRuntime};
use moss_download::usenet_testkit::{mkv, nzb_of, posted, LoopbackServer};
use moss_download::Verify;
use moss_platform::api;
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;

const SETTINGS: &str = "/api/v1/admin/downloader/settings";
const PAUSE: &str = "/api/v1/admin/downloader/pause";

struct Env {
    _db: dbtest::TestDb,
    _folder: tempfile::TempDir,
    usenet: Arc<UsenetRuntime>,
    store: Store,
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
        app: mux.router(),
        usenet,
        _folder: folder,
        _db: db,
    }
}

impl Env {
    /// `admin`: `None` is signed out, `Some(false)` a user who is not an
    /// administrator.
    async fn call(
        &self,
        method: Method,
        uri: &str,
        admin: Option<bool>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(uri);
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let mut request = request
            .body(match body {
                Some(b) => Body::from(b.to_string()),
                None => Body::empty(),
            })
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

    async fn admin(&self, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.call(method, uri, Some(true), body).await
    }

    async fn put_settings(&self, body: Value) -> (StatusCode, Value) {
        self.admin(Method::PUT, SETTINGS, Some(body)).await
    }
}

fn code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("")
}

fn field(body: &Value) -> &str {
    body["error"]["details"]["field"].as_str().unwrap_or("")
}

#[tokio::test]
async fn a_new_server_runs_on_the_default_settings() {
    let env = env().await;
    let (status, body) = env.admin(Method::GET, SETTINGS, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "speed_limit_bytes_per_second": null,
            "verify": "header",
            "repair": "on",
            "on_unhealthy": "research",
            "fast_start": {
                "fast_start": true,
                "fast_start_bytes": 20_000_000_000u64,
                "fast_start_head_bytes": 33_554_432,
                "fast_start_tail_bytes": 2_097_152,
                "fast_start_max_age_days": 0
            },
            "prefetch": {
                "prefetch_continue": true,
                "prefetch_next_episode": true,
                "prefetch_hover": true,
                "prefetch_title_open": true,
                "prefetch_connections": 2,
                "prefetch_hover_dwell_ms": 500,
                "prefetch_per_minute": 30
            }
        })
    );
}

#[tokio::test]
async fn a_replace_is_stored_whole_and_a_field_left_out_takes_its_default() {
    let env = env().await;
    let (status, body) = env
        .put_settings(json!({
            "speed_limit_bytes_per_second": 5_000_000,
            "verify": "full",
            "repair": "off",
            "on_unhealthy": "nothing",
            "fast_start": { "fast_start": false, "fast_start_head_bytes": 8_388_608 },
            "prefetch": { "prefetch_hover": false, "prefetch_connections": 4 }
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, got) = env.admin(Method::GET, SETTINGS, None).await;
    assert_eq!(got, body);
    assert_eq!(got["speed_limit_bytes_per_second"], 5_000_000);
    assert_eq!(got["verify"], "full");
    assert_eq!(got["repair"], "off");
    assert_eq!(got["on_unhealthy"], "nothing");
    assert_eq!(got["fast_start"]["fast_start"], false);
    assert_eq!(got["fast_start"]["fast_start_head_bytes"], 8_388_608);
    assert_eq!(got["fast_start"]["fast_start_tail_bytes"], 2_097_152);
    assert_eq!(got["prefetch"]["prefetch_hover"], false);
    assert_eq!(got["prefetch"]["prefetch_connections"], 4);
    assert_eq!(got["prefetch"]["prefetch_per_minute"], 30);

    // Sending the limit as null, or leaving it out, is no limit.
    let (status, body) = env.put_settings(json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["speed_limit_bytes_per_second"], Value::Null);
    assert_eq!(body["verify"], "header");
}

#[tokio::test]
async fn settings_that_break_a_rule_are_refused_naming_the_field() {
    let env = env().await;
    let cases = [
        (
            json!({ "speed_limit_bytes_per_second": 102_399 }),
            "speed_limit_bytes_per_second",
        ),
        (
            json!({ "speed_limit_bytes_per_second": -1 }),
            "speed_limit_bytes_per_second",
        ),
        (json!({ "verify": "sometimes" }), "verify"),
        (json!({ "repair": "maybe" }), "repair"),
        (json!({ "on_unhealthy": "panic" }), "on_unhealthy"),
        (
            json!({ "fast_start": { "fast_start_bytes": 1000 } }),
            "fast_start_bytes",
        ),
        (
            // More than any data volume has free.
            json!({ "fast_start": { "fast_start_bytes": 1_000_000_000_000_000u64 } }),
            "fast_start_bytes",
        ),
        (
            json!({ "fast_start": { "fast_start_head_bytes": 1 } }),
            "fast_start_head_bytes",
        ),
        (
            json!({ "fast_start": { "fast_start_tail_bytes": 999_999_999 } }),
            "fast_start_tail_bytes",
        ),
        (
            json!({ "fast_start": { "fast_start_max_age_days": 366 } }),
            "fast_start_max_age_days",
        ),
        (
            json!({ "prefetch": { "prefetch_connections": 0 } }),
            "prefetch_connections",
        ),
        (
            json!({ "prefetch": { "prefetch_connections": 9 } }),
            "prefetch_connections",
        ),
        (
            json!({ "prefetch": { "prefetch_hover_dwell_ms": 3001 } }),
            "prefetch_hover_dwell_ms",
        ),
        (
            json!({ "prefetch": { "prefetch_per_minute": 0 } }),
            "prefetch_per_minute",
        ),
    ];
    for (body, expected) in cases {
        let (status, answer) = env.put_settings(body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(code(&answer), "invalid_downloader_settings", "{answer}");
        assert_eq!(field(&answer), expected, "{answer}");
    }
    // A field the settings do not have, and the old per-client place of one.
    let (status, _) = env.put_settings(json!({ "idle_connections": 2 })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Nothing was stored.
    let (_, got) = env.admin(Method::GET, SETTINGS, None).await;
    assert_eq!(got["verify"], "header");
    assert_eq!(got["speed_limit_bytes_per_second"], Value::Null);
}

#[tokio::test]
async fn the_routes_are_for_administrators() {
    let env = env().await;
    let routes = [
        (Method::GET, SETTINGS, None),
        (Method::PUT, SETTINGS, Some(json!({}))),
        (Method::PUT, PAUSE, Some(json!({ "minutes": 5 }))),
        (Method::DELETE, PAUSE, None),
    ];
    for (method, uri, body) in routes {
        let (status, _) = env.call(method.clone(), uri, None, body.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        let (status, _) = env.call(method.clone(), uri, Some(false), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
    }
    // Nothing was paused.
    assert_eq!(
        env.store
            .downloader()
            .pause(Timestamp::now())
            .await
            .unwrap(),
        Pause::Running
    );
}

#[tokio::test]
async fn a_pause_is_stored_with_its_end_and_a_resume_clears_it() {
    let env = env().await;
    let before = Timestamp::now();
    let (status, body) = env
        .admin(Method::PUT, PAUSE, Some(json!({ "minutes": 15 })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["paused"], true);
    let resume = Timestamp::parse_rfc3339(body["resume_at"].as_str().unwrap()).unwrap();
    let fifteen = 15 * 60_000;
    assert!(
        (before.0 + fifteen..=Timestamp::now().0 + fifteen).contains(&resume.0),
        "{body}"
    );
    // A new handle on the database, as after a restart, finds it.
    let stored = Store::new(env.store.db()).downloader();
    assert_eq!(stored.pause(before).await.unwrap(), Pause::Until(resume));

    // Longer than a day is refused; so is none at all, and the pause stays.
    for minutes in [0, -5, 1441] {
        let (status, body) = env
            .admin(Method::PUT, PAUSE, Some(json!({ "minutes": minutes })))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{minutes}: {body}");
        assert_eq!(code(&body), "invalid_downloader_settings");
        assert_eq!(field(&body), "minutes");
    }
    assert_eq!(stored.pause(before).await.unwrap(), Pause::Until(resume));

    // A pause without a time holds until resumed.
    let (status, body) = env
        .admin(Method::PUT, PAUSE, Some(json!({ "minutes": null })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "paused": true, "resume_at": null }));
    assert_eq!(stored.pause(before).await.unwrap(), Pause::Held);

    // Settings saved meanwhile keep the pause.
    let (status, _) = env.put_settings(json!({ "verify": "full" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stored.pause(before).await.unwrap(), Pause::Held);

    let (status, body) = env.admin(Method::DELETE, PAUSE, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "paused": false, "resume_at": null }));
    assert_eq!(stored.pause(before).await.unwrap(), Pause::Running);
    // Resuming a running downloader is not an error.
    let (status, _) = env.admin(Method::DELETE, PAUSE, None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_pause_that_has_run_out_reads_as_running() {
    let env = env().await;
    let stored = env.store.downloader();
    let at = Timestamp(1_700_000_000_000);
    stored.set_pause(Pause::Until(at)).await.unwrap();
    assert_eq!(
        stored.pause(Timestamp(at.0 - 1)).await.unwrap(),
        Pause::Until(at)
    );
    assert_eq!(stored.pause(at).await.unwrap(), Pause::Running);
}

fn usenet_client(name: &str, host: &str) -> Value {
    json!({
        "name": name, "kind": "usenet", "host": host, "port": 563, "username": "u",
        "secret": "p", "connections": 4, "idle_connections": 0
    })
}

#[tokio::test]
async fn a_client_no_longer_takes_or_shows_the_downloader_settings() {
    let env = env().await;
    let (status, created) = env
        .admin(
            Method::POST,
            "/api/v1/admin/download-clients",
            Some(usenet_client("A", "fs-a.invalid")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    for key in [
        "verify",
        "repair",
        "on_unhealthy",
        "fast_start",
        "fast_start_bytes",
        "prefetch_hover",
        "prefetch_connections",
    ] {
        assert!(created.get(key).is_none(), "the client shows {key}");
    }
    assert_eq!(created["idle_connections"], 0);
    assert_eq!(created["connections"], 4);

    for key in ["verify", "fast_start", "prefetch_continue"] {
        let mut body = usenet_client("B", "fs-b.invalid");
        body[key] = json!("full");
        let (status, answer) = env
            .admin(Method::POST, "/api/v1/admin/download-clients", Some(body))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{key}: {answer}");
    }
}

/// A change to the settings reaches the engine that is running, without a
/// restart, and a server added later starts on them. Download ahead never
/// takes more connections than the server has to spare.
#[tokio::test]
async fn a_change_reaches_a_running_engine() {
    let env = env().await;
    let (status, created) = env
        .admin(
            Method::POST,
            "/api/v1/admin/download-clients",
            Some(usenet_client("A", "fs-a.invalid")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let server = moss_download::engine_usenet::Server::of(
        &env.store
            .connection(
                &env.store
                    .get_client(created["id"].as_str().unwrap())
                    .await
                    .unwrap()
                    .settings,
                &Default::default(),
            )
            .await
            .unwrap(),
    );
    let engine = env.usenet.engine(&server).await.unwrap();
    let store = Arc::clone(engine.fast_start().unwrap());
    assert!(store.settings().fast_start);
    assert_eq!(store.settings().prefetch_connections, 2);

    let (status, body) = env
        .put_settings(json!({
            "fast_start": { "fast_start": false, "fast_start_head_bytes": 8_388_608 },
            "prefetch": { "prefetch_connections": 8, "prefetch_per_minute": 7 }
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let now = store.settings();
    assert!(!now.fast_start);
    assert_eq!(now.fast_start_head_bytes, 8_388_608);
    assert_eq!(now.prefetch_per_minute, 7);
    // The server has 4 connections: at most 3 for download ahead.
    assert_eq!(now.prefetch_connections, 3);
    // Its own idle connections are its own.
    assert_eq!(now.idle_connections, 0);
}

#[tokio::test]
async fn a_stored_client_that_still_holds_the_old_settings_reads() {
    // A body as the server wrote it before the settings moved.
    let body = r#"{"name":"A","kind":"usenet","host":"h","port":563,"use_tls":true,"url_base":"","username":"u","category":"kownip","priority":1,"enabled":true,"remove_completed":true,"remove_failed":true,"connections":8,"verify":"full","on_unhealthy":"remove","repair":"off","fast_start":true,"fast_start_bytes":5000000000,"prefetch_hover":false,"idle_connections":3}"#;
    let s: moss_acquisition::clients::model::ClientSettings = serde_json::from_str(body).unwrap();
    assert_eq!(s.idle_connections, Some(3));
    assert_eq!(s.connections, Some(8));
}

const DOWNLOADER: &str = "/api/v1/admin/downloader";
const WITHIN: Duration = Duration::from_secs(30);
const ARTICLE: usize = 16 << 10;

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(WITHIN, f)
        .await
        .expect("did not happen in time")
}

impl Env {
    /// A built-in Usenet client on the loopback server, synced into the
    /// runtime the way a change to a client is, and its engine.
    async fn loopback_engine(&self, nntp: &LoopbackServer) -> Arc<UsenetEngine> {
        let client = settings("News", "usenet", "127.0.0.1", nntp.addr().port(), true);
        self.store
            .create_client(
                "c",
                &client,
                &Secret::new("p"),
                Timestamp(1_700_000_000_000),
            )
            .await
            .unwrap();
        sync_runtime(&self.store.db(), &self.usenet).await.unwrap();
        self.usenet.engine(&server(&client)).await.unwrap()
    }

    /// Fires each time a job completes or fails.
    fn settled(&self) -> Arc<tokio::sync::Notify> {
        let settled = Arc::new(tokio::sync::Notify::new());
        let hook = Arc::clone(&settled);
        self.usenet.on_settled(move || hook.notify_one());
        settled
    }

    /// An enabled built-in Usenet client nobody can reach, so that the snapshot
    /// has a downloader to show.
    async fn unreachable_client(&self) {
        let client = settings("News", "usenet", "unreachable.invalid", 563, true);
        self.store
            .create_client(
                "c",
                &client,
                &Secret::new("p"),
                Timestamp(1_700_000_000_000),
            )
            .await
            .unwrap();
    }

    async fn downloader(&self) -> Value {
        let (status, body) = self.admin(Method::GET, DOWNLOADER, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["usenet"].clone()
    }

    /// What is stored, read raw: a pause that has run out still shows.
    async fn stored_pause(&self) -> Pause {
        self.store.downloader().pause(Timestamp(0)).await.unwrap()
    }
}

/// The pause route holds a download that is running, at the next article, and
/// resuming lets it finish whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_pause_route_holds_a_download_under_way_and_resume_releases_it() {
    let data = mkv(ARTICLE * 8);
    let post = posted("hold", "movie.mkv", &data, 1_700_000_000);
    let articles = post.articles.clone();
    let nzb = nzb_of(&[post]);
    let nntp = LoopbackServer::start(articles.clone()).await.unwrap();
    let env = env().await;
    let engine = env.loopback_engine(&nntp).await;
    let settled = env.settled();

    // The download's read-ahead asks for the sixth article, which waits.
    let (arrived, release) = nntp.hold_article(&articles[5].message_id);
    engine
        .add(&nzb, "The.Movie.2021", "kownip", false, Verify::Header)
        .unwrap();
    within(arrived).await.unwrap();
    let (status, body) = env
        .admin(Method::PUT, PAUSE, Some(json!({ "minutes": null })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(env.usenet.pause(), Some(EnginePause::Indefinite));
    let _ = release.send(());
    within(env.usenet.wait_parked(1)).await;

    let held = env.downloader().await;
    assert_eq!(held["paused"], true);
    assert_eq!(held["resume_at"], Value::Null);
    let job = &held["jobs"][0];
    assert_eq!(job["state"], "waiting");
    assert!(job["articles"]["done"].as_u64().unwrap() <= 6, "{job}");
    assert_eq!(held["activity"]["downloads"], 0, "a held download is idle");

    let (status, body) = env.admin(Method::DELETE, PAUSE, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(env.usenet.pause(), None);
    within(settled.notified()).await;
    let done = env.downloader().await;
    assert_eq!(done["paused"], false);
    assert_eq!(done["jobs"][0]["state"], "completed");
    assert_eq!(done["jobs"][0]["articles"]["done"], 8);
}

/// A pause for a duration is told to the engine as the end the answer gave,
/// and replacing the settings does not undo it.
#[tokio::test]
async fn a_timed_pause_reaches_the_engine_with_its_end() {
    let env = env().await;
    env.unreachable_client().await;
    let (status, body) = env
        .admin(Method::PUT, PAUSE, Some(json!({ "minutes": 15 })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let resume = Timestamp::parse_rfc3339(body["resume_at"].as_str().unwrap()).unwrap();
    let at = SystemTime::UNIX_EPOCH + Duration::from_millis(resume.0 as u64);
    assert_eq!(env.usenet.pause(), Some(EnginePause::Until(at)));
    let usenet = env.downloader().await;

    // The snapshot is the engine's copy of the stored pause: they agree.
    assert_eq!(usenet["paused"], true);
    assert_eq!(usenet["resume_at"], body["resume_at"]);

    let (status, _) = env.put_settings(json!({ "verify": "full" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(env.usenet.pause(), Some(EnginePause::Until(at)));
}

/// A timed pause ends by itself: the held download goes on at the time, and
/// the snapshot and the store then say running. The pause is 250 ms of real
/// time; the test waits on the engine's own notification, not on a poll.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_timed_pause_that_ends_by_itself_reads_as_running_everywhere() {
    let data = mkv(ARTICLE * 8);
    let post = posted("timed", "movie.mkv", &data, 1_700_000_000);
    let articles = post.articles.clone();
    let nzb = nzb_of(&[post]);
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let env = env().await;
    let engine = env.loopback_engine(&nntp).await;
    let settled = env.settled();

    let end = Timestamp(Timestamp::now().0 + 250);
    env.store
        .downloader()
        .set_pause(Pause::Until(end))
        .await
        .unwrap();
    sync_runtime(&env.store.db(), &env.usenet).await.unwrap();
    engine
        .add(&nzb, "The.Movie.2021", "kownip", false, Verify::Full)
        .unwrap();
    within(env.usenet.wait_parked(1)).await;
    assert_eq!(env.downloader().await["paused"], true);

    within(env.usenet.wait_parked(0)).await;
    within(settled.notified()).await;
    let usenet = env.downloader().await;
    assert_eq!(usenet["paused"], false);
    assert_eq!(usenet["resume_at"], Value::Null);
    assert_eq!(usenet["jobs"][0]["state"], "completed");
    assert_eq!(
        env.store
            .downloader()
            .pause(Timestamp::now())
            .await
            .unwrap(),
        Pause::Running
    );

    // The row still says paused until something looks; the next sync clears it.
    assert_eq!(env.stored_pause().await, Pause::Until(end));
    sync_runtime(&env.store.db(), &env.usenet).await.unwrap();
    assert_eq!(env.stored_pause().await, Pause::Running);
}

#[tokio::test]
async fn the_speed_limit_reaches_the_engine_and_leaving_it_out_lifts_it() {
    let env = env().await;
    env.unreachable_client().await;
    assert_eq!(env.usenet.speed_limit(), None);
    let (status, body) = env
        .put_settings(json!({ "speed_limit_bytes_per_second": 5_000_000 }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(env.usenet.speed_limit(), Some(5_000_000));
    assert_eq!(
        env.downloader().await["speed_limit_bytes_per_second"],
        5_000_000
    );

    // A refused change leaves the limit as it was.
    let (status, _) = env
        .put_settings(json!({ "speed_limit_bytes_per_second": 1 }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(env.usenet.speed_limit(), Some(5_000_000));

    let (status, _) = env.put_settings(json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(env.usenet.speed_limit(), None);
    assert_eq!(
        env.downloader().await["speed_limit_bytes_per_second"],
        Value::Null
    );
}

/// What the server does at start: it syncs the stored settings into a new
/// runtime. A pause that was set stays set and a limit stays in force.
#[tokio::test]
async fn a_start_applies_the_stored_pause_and_limit() {
    let env = env().await;
    let stored = env.store.downloader();
    let s = moss_acquisition::clients::downloader::DownloaderSettings {
        speed_limit_bytes_per_second: Some(2_000_000),
        ..Default::default()
    };
    stored.put(&s).await.unwrap();

    let folder = tempfile::tempdir().unwrap();
    let fresh = UsenetRuntime::new(folder.path().to_path_buf());
    sync_runtime(&env.store.db(), &fresh).await.unwrap();
    assert_eq!(fresh.pause(), None);
    assert_eq!(fresh.speed_limit(), Some(2_000_000));

    stored.set_pause(Pause::Held).await.unwrap();
    let fresh = UsenetRuntime::new(folder.path().to_path_buf());
    sync_runtime(&env.store.db(), &fresh).await.unwrap();
    assert_eq!(fresh.pause(), Some(EnginePause::Indefinite));
    assert_eq!(fresh.speed_limit(), Some(2_000_000));

    let end = Timestamp(Timestamp::now().0 + 3_600_000);
    stored.set_pause(Pause::Until(end)).await.unwrap();
    let fresh = UsenetRuntime::new(folder.path().to_path_buf());
    sync_runtime(&env.store.db(), &fresh).await.unwrap();
    let at = SystemTime::UNIX_EPOCH + Duration::from_millis(end.0 as u64);
    assert_eq!(fresh.pause(), Some(EnginePause::Until(at)));
    assert_eq!(env.stored_pause().await, Pause::Until(end));
}

/// A timed pause that ran out while the server was down does not hold the
/// downloads, and the store stops saying paused.
#[tokio::test]
async fn a_start_clears_a_stored_pause_that_has_run_out() {
    let env = env().await;
    let stored = env.store.downloader();
    let end = Timestamp(Timestamp::now().0 - 1_000);
    stored.set_pause(Pause::Until(end)).await.unwrap();
    assert_eq!(env.stored_pause().await, Pause::Until(end));

    let folder = tempfile::tempdir().unwrap();
    let fresh = UsenetRuntime::new(folder.path().to_path_buf());
    sync_runtime(&env.store.db(), &fresh).await.unwrap();
    assert_eq!(fresh.pause(), None);
    assert_eq!(env.stored_pause().await, Pause::Running);
    assert!(!fresh.snapshot().await.paused);
}
