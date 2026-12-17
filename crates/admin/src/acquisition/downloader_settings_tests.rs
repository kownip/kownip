//! The downloader settings and pause routes: what they store, what they
//! refuse, who may call them, and that a change reaches a running engine.
//! Hosts end in `.invalid`, so no provider is ever reached.

use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::Handler;
use moss_acquisition::clients::downloader::Pause;
use moss_acquisition::clients::store::Store;
use moss_download::engine_usenet::UsenetRuntime;
use moss_platform::api;
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};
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
