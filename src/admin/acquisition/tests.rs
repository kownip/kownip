use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::*;
use crate::acquisition::clients::store::Store;
use moss_mock::http::{closed_port, ok, FakeHttp, Seen};
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};

const ADMIN: Option<bool> = Some(true);

fn router(db: &moss_platform::db::Db) -> axum::Router {
    let mut mux = api::Mux::new();
    Handler::new(
        Store::new(db.clone()),
        crate::acquisition::quality::Store::new(db.clone()),
        crate::acquisition::poll::PollWaker::default(),
    )
    .routes(&mut mux);
    mux.router()
}

async fn app() -> (axum::Router, dbtest::TestDb) {
    let db = dbtest::open_test_db().await;
    (router(db.db()), db)
}

async fn call(
    app: &axum::Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    admin: Option<bool>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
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
    let response = app.clone().oneshot(request).await.unwrap();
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

fn indexer(name: &str, base_url: &str) -> Value {
    json!({
        "name": name,
        "kind": "newznab",
        "base_url": base_url,
        "api_key": "k3y",
        "categories": [2000, 2040, 2000],
    })
}

/// Adds the indexer whose base URL is `fake`, so grab links on the fake may
/// reach it on loopback (`indexer::outbound`), and returns its id.
async fn fake_indexer(app: &axum::Router, fake: &FakeHttp) -> String {
    let (status, made) = call(
        app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(indexer("Fake", &fake.url())),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    made["id"].as_str().unwrap().to_string()
}

fn sab(name: &str, port: u16) -> Value {
    json!({
        "name": name,
        "kind": "sabnzbd",
        "host": "127.0.0.1",
        "port": port,
        "secret": "sabkey",
    })
}

const CAPS: &str = r#"<caps><limits max="100"/><searching>
  <search available="yes" supportedParams="q"/>
  <movie-search available="yes" supportedParams="q,imdbid"/>
</searching></caps>"#;

fn indexer_responder(seen: &Seen) -> moss_mock::http::Reply {
    if seen.q("apikey") != "k3y" {
        return ok(r#"<error code="100" description="Incorrect user credentials"/>"#);
    }
    ok(CAPS)
}

fn sab_responder(seen: &Seen) -> moss_mock::http::Reply {
    if seen.q("mode") != "version" && seen.q("apikey") != "sabkey" {
        return ok(r#"{"status": false, "error": "API Key Incorrect"}"#);
    }
    match seen.q("mode") {
        "version" => ok(r#"{"version": "4.5.1"}"#),
        "get_config" => ok(
            r#"{"config": {"misc": {"complete_dir": "/downloads/complete"},
            "categories": [{"name": "kownip", "dir": ""}]}}"#,
        ),
        "queue" => ok(r#"{"queue": {"paused": false, "slots": []}}"#),
        "history" => ok(r#"{"history": {"slots": [
            {"nzo_id": "n1", "name": "Done", "category": "kownip", "status": "Completed",
             "bytes": 10, "storage": "/downloads/complete/Done"}]}}"#),
        _ => ok("{}"),
    }
}

#[tokio::test]
async fn the_routes_need_an_administrator() {
    let (app, _db) = app().await;
    for (method, uri) in [
        (Method::GET, "/api/v1/admin/indexers"),
        (Method::POST, "/api/v1/admin/indexer-tests"),
        (Method::GET, "/api/v1/admin/download-clients"),
        (Method::GET, "/api/v1/admin/download-clients/x/items"),
        (Method::POST, "/api/v1/admin/download-client-tests"),
        (Method::DELETE, "/api/v1/admin/remote-path-mappings/x"),
    ] {
        let (status, _) = call(&app, method.clone(), uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        let (status, _) = call(&app, method.clone(), uri, None, Some(false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
    }
}

#[tokio::test]
async fn indexers_are_created_read_changed_and_deleted() {
    let (app, _db) = app().await;
    let (status, created) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(indexer("My Indexer", "https://indexer.example/")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["name"], "My Indexer");
    assert_eq!(created["base_url"], "https://indexer.example");
    assert_eq!(created["api_path"], "/api");
    assert_eq!(created["categories"], json!([2000, 2040]));
    assert_eq!(created["priority"], 25);
    assert_eq!(created["enable_automatic_search"], true);
    assert_eq!(created["minimum_seeders"], 1);
    assert_eq!(created["protocol"], "usenet");
    assert_eq!(created["api_key_set"], true);
    assert_eq!(created["caps"], Value::Null);
    assert!(created.get("api_key").is_none(), "the key is never shown");
    assert!(!created.to_string().contains("k3y"));

    let (status, list) = call(&app, Method::GET, "/api/v1/admin/indexers", None, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    // A replace without a key keeps the stored key.
    let mut body = indexer("Renamed", "https://indexer.example");
    body.as_object_mut().unwrap().remove("api_key");
    body["kind"] = json!("torznab");
    body["priority"] = json!(3);
    let uri = format!("/api/v1/admin/indexers/{id}");
    let (status, changed) = call(&app, Method::PUT, &uri, Some(body.clone()), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["name"], "Renamed");
    assert_eq!(changed["protocol"], "torrent");
    assert_eq!(changed["priority"], 3);
    assert_eq!(changed["api_key_set"], true);

    // An empty key clears it.
    body["api_key"] = json!("");
    let (_, changed) = call(&app, Method::PUT, &uri, Some(body), ADMIN).await;
    assert_eq!(changed["api_key_set"], false);

    let (status, got) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["name"], "Renamed");

    let (status, _) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    for method in [Method::GET, Method::DELETE] {
        let (status, body) = call(&app, method, &uri, None, ADMIN).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(code(&body), "not_found");
        assert_eq!(body["error"]["details"]["resource"], "indexer");
    }
    let (status, _) = call(
        &app,
        Method::PUT,
        &uri,
        Some(indexer("X", "https://x")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn indexer_refusals() {
    let (app, _db) = app().await;
    let post = |body: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/v1/admin/indexers",
                Some(body),
                ADMIN,
            )
            .await
        }
    };
    let (status, _) = post(indexer("Taken", "https://a.example")).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = post(indexer(" taken ", "https://b.example")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(code(&body), "indexer_name_taken");
    assert_eq!(body["error"]["details"]["field"], "name");

    let cases: Vec<(Value, &str, &str)> = vec![
        (
            json!({"name": "", "kind": "newznab", "base_url": "https://x"}),
            "invalid_indexer",
            "name",
        ),
        (
            json!({"name": "a".repeat(101), "kind": "newznab", "base_url": "https://x"}),
            "invalid_indexer",
            "name",
        ),
        (
            json!({"name": "A", "kind": "rss", "base_url": "https://x"}),
            "invalid_kind",
            "kind",
        ),
        (
            json!({"name": "A", "base_url": "https://x"}),
            "invalid_kind",
            "kind",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "indexer.example"}),
            "invalid_indexer",
            "base_url",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x/?apikey=1"}),
            "invalid_indexer",
            "base_url",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "priority": 0}),
            "invalid_indexer",
            "priority",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "priority": 51}),
            "invalid_indexer",
            "priority",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "categories": [-1]}),
            "invalid_indexer",
            "categories",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "minimum_seeders": -1}),
            "invalid_indexer",
            "minimum_seeders",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "api_path": "/api?x"}),
            "invalid_indexer",
            "api_path",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "query_limit": 0}),
            "invalid_indexer",
            "query_limit",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "grab_limit": 1_000_001}),
            "invalid_indexer",
            "grab_limit",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "limit_period": "week"}),
            "invalid_indexer",
            "limit_period",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "search_pages": 11}),
            "invalid_indexer",
            "search_pages",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "cache_minutes": 1441}),
            "invalid_indexer",
            "cache_minutes",
        ),
        (
            json!({"name": "A", "kind": "newznab", "base_url": "https://x", "download_client_id": "nope"}),
            "invalid_indexer",
            "download_client_id",
        ),
    ];
    for (body, want_code, field) in cases {
        let (status, answer) = post(body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(code(&answer), want_code, "{body}");
        assert_eq!(answer["error"]["details"]["field"], field, "{body}");
    }
    let (status, answer) =
        post(json!({"name": "A", "kind": "newznab", "base_url": "https://x", "bogus": 1})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(code(&answer), "invalid_json");
}

#[tokio::test]
async fn indexer_limits_status_and_resume() {
    let (app, db) = app().await;
    let (status, created) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(indexer("Plain", "https://a.example")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(created["limit_period"], "day");
    assert_eq!(created["search_pages"], 3);
    assert_eq!(created["cache_minutes"], 60);
    assert!(created.get("query_limit").is_none_or(Value::is_null));
    assert_eq!(created["status"]["state"], "ok");
    assert_eq!(created["status"]["queries_used"], 0);

    // A torrent client cannot take a Usenet indexer's grabs.
    let (_, qbit) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(json!({"name": "Q", "kind": "qbittorrent", "host": "127.0.0.1"})),
        ADMIN,
    )
    .await;
    let (_, sab_client) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("S", 8080)),
        ADMIN,
    )
    .await;
    let mut body = indexer("Limited", "https://b.example");
    body["query_limit"] = json!(100);
    body["grab_limit"] = json!(5);
    body["limit_period"] = json!("hour");
    body["search_pages"] = json!(1);
    body["cache_minutes"] = json!(0);
    body["download_client_id"] = qbit["id"].clone();
    let (status, answer) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(body.clone()),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["details"]["field"], "download_client_id");
    body["download_client_id"] = sab_client["id"].clone();
    let (status, limited) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(body),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{limited}");
    assert_eq!(limited["query_limit"], 100);
    assert_eq!(limited["grab_limit"], 5);
    assert_eq!(limited["limit_period"], "hour");
    assert_eq!(limited["search_pages"], 1);
    assert_eq!(limited["cache_minutes"], 0);
    assert_eq!(limited["download_client_id"], sab_client["id"]);

    // A failure shows in the status; resuming clears it.
    let id = limited["id"].as_str().unwrap().to_string();
    let health = crate::acquisition::health::Health::new(db.db().clone());
    let now = Timestamp::now();
    health
        .record(&id, crate::acquisition::health::HitKind::Query, 4, now)
        .await
        .unwrap();
    health
        .failed(&id, &FetchError::Http(503), now)
        .await
        .unwrap();
    let uri = format!("/api/v1/admin/indexers/{id}");
    let (_, got) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(got["status"]["state"], "failing");
    assert_eq!(got["status"]["failures"], 1);
    assert_eq!(got["status"]["queries_used"], 4);
    assert!(got["status"]["paused_until"].is_string());
    assert_eq!(got["status"]["last_error"], "indexer: HTTP 503");
    let (_, list) = call(&app, Method::GET, "/api/v1/admin/indexers", None, ADMIN).await;
    let shown = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id.as_str())
        .unwrap();
    assert_eq!(shown["status"]["state"], "failing");

    let (status, resumed) = call(&app, Method::POST, &format!("{uri}/resume"), None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{resumed}");
    assert_eq!(resumed["status"]["state"], "ok");
    assert_eq!(resumed["status"]["failures"], 0);
    assert_eq!(
        resumed["status"]["queries_used"], 4,
        "a resume keeps the count"
    );
    let (status, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers/nope/resume",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A used-up limit shows as its own state.
    let mut body = indexer("Tiny", "https://c.example");
    body["query_limit"] = json!(4);
    let (_, tiny) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(body),
        ADMIN,
    )
    .await;
    let tiny_id = tiny["id"].as_str().unwrap();
    health
        .record(tiny_id, crate::acquisition::health::HitKind::Query, 4, now)
        .await
        .unwrap();
    let (_, got) = call(
        &app,
        Method::GET,
        &format!("/api/v1/admin/indexers/{tiny_id}"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(got["status"]["state"], "query_limit");
    assert!(got["status"]["paused_until"].is_string());
}

#[tokio::test]
async fn an_indexer_test_reads_caps_and_keeps_them_for_the_saved_indexer() {
    let fake = FakeHttp::start(indexer_responder).await;
    let (app, _db) = app().await;

    // An unsaved indexer.
    let (status, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexer-tests",
        Some(indexer("New", &fake.url())),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["ok"], true);
    assert_eq!(
        result["caps"]["movie_search"]["params"],
        json!(["q", "imdbid"])
    );
    assert_eq!(fake.seen()[0].q("t"), "caps");

    // A wrong key.
    let mut wrong = indexer("New", &fake.url());
    wrong["api_key"] = json!("nope");
    let (_, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexer-tests",
        Some(wrong),
        ADMIN,
    )
    .await;
    assert_eq!(result["ok"], false);
    assert_eq!(result["error"]["code"], "auth");

    // A saved indexer: the stored key is used and the caps are kept.
    let (_, created) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(indexer("Saved", &fake.url())),
        ADMIN,
    )
    .await;
    let id = created["id"].as_str().unwrap().to_string();
    let mut body = indexer("Saved", &fake.url());
    body.as_object_mut().unwrap().remove("api_key");
    body["id"] = json!(id);
    let (_, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexer-tests",
        Some(body.clone()),
        ADMIN,
    )
    .await;
    assert_eq!(result["ok"], true, "{result}");
    let uri = format!("/api/v1/admin/indexers/{id}");
    let (_, got) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(got["caps"]["limit_max"], 100);

    // Moving the indexer to another server drops the caps.
    let mut moved = indexer("Saved", "https://elsewhere.example");
    moved.as_object_mut().unwrap().remove("api_key");
    let (_, got) = call(&app, Method::PUT, &uri, Some(moved), ADMIN).await;
    assert_eq!(got["caps"], Value::Null);

    // An unknown saved id.
    body["id"] = json!("missing");
    let (status, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexer-tests",
        Some(body),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_unreachable_indexer_is_a_failed_test() {
    let port = closed_port().await;
    let (app, _db) = app().await;
    let (status, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexer-tests",
        Some(indexer("Down", &format!("http://127.0.0.1:{port}"))),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["ok"], false);
    assert_eq!(result["error"]["code"], "connect");
    assert!(!result.to_string().contains("k3y"), "the key must not leak");
}

#[tokio::test]
async fn download_clients_are_created_read_changed_and_deleted() {
    let (app, _db) = app().await;
    let (status, created) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(json!({"name": "SAB", "kind": "sabnzbd", "host": "sab.lan", "secret": "sabkey"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["port"], 8080);
    assert_eq!(created["category"], "kownip");
    assert_eq!(created["priority"], 1);
    assert_eq!(created["enabled"], true);
    assert_eq!(created["remove_completed"], true);
    assert_eq!(created["protocol"], "usenet");
    assert_eq!(created["secret_set"], true);
    assert!(created.get("secret").is_none());
    assert!(!created.to_string().contains("sabkey"));

    let uri = format!("/api/v1/admin/download-clients/{id}");
    let body = json!({"name": "qB", "kind": "qbittorrent", "host": "[::1]", "port": 8081,
                      "username": "admin", "category": "films", "enabled": false});
    let (status, changed) = call(&app, Method::PUT, &uri, Some(body), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["host"], "::1");
    assert_eq!(changed["protocol"], "torrent");
    assert_eq!(changed["category"], "films");
    assert_eq!(changed["enabled"], false);
    assert_eq!(changed["secret_set"], true, "kept");

    let (_, list) = call(
        &app,
        Method::GET,
        "/api/v1/admin/download-clients",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(list["items"][0]["name"], "qB");

    let (status, _) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["details"]["resource"], "download client");
}

#[tokio::test]
async fn download_client_refusals() {
    let (app, _db) = app().await;
    let post = |body: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/v1/admin/download-clients",
                Some(body),
                ADMIN,
            )
            .await
        }
    };
    let (status, _) = post(sab("Taken", 8080)).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = post(sab("TAKEN", 9090)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(code(&body), "download_client_name_taken");

    let cases: Vec<(Value, &str, &str)> = vec![
        (
            json!({"name": "A", "kind": "rtorrent", "host": "x"}),
            "invalid_kind",
            "kind",
        ),
        (
            json!({"name": "A", "kind": "sabnzbd", "host": ""}),
            "invalid_download_client",
            "host",
        ),
        (
            json!({"name": "A", "kind": "sabnzbd", "host": "http://x"}),
            "invalid_download_client",
            "host",
        ),
        (
            json!({"name": "A", "kind": "sabnzbd", "host": "x/y"}),
            "invalid_download_client",
            "host",
        ),
        (
            json!({"name": "A", "kind": "sabnzbd", "host": "x", "port": 0}),
            "invalid_download_client",
            "port",
        ),
        (
            json!({"name": "A", "kind": "sabnzbd", "host": "x", "port": 65536}),
            "invalid_download_client",
            "port",
        ),
        (
            json!({"name": "A", "kind": "sabnzbd", "host": "x", "priority": 99}),
            "invalid_download_client",
            "priority",
        ),
        (
            json!({"name": "A", "kind": "sabnzbd", "host": "x", "secret": "s".repeat(501)}),
            "invalid_download_client",
            "secret",
        ),
    ];
    for (body, want_code, field) in cases {
        let (status, answer) = post(body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(code(&answer), want_code, "{body}");
        assert_eq!(answer["error"]["details"]["field"], field, "{body}");
    }
}

#[tokio::test]
async fn a_client_test_maps_the_output_folders() {
    let fake = FakeHttp::start(sab_responder).await;
    let (app, _db) = app().await;
    let local = tempfile::tempdir().unwrap();
    let local_path = local.path().to_str().unwrap().to_string();
    let (status, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/remote-path-mappings",
        Some(json!({"host": "127.0.0.1", "remote_path": "/downloads/complete", "local_path": local_path})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-client-tests",
        Some(sab("SAB", fake.port)),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["version"], "4.5.1");
    assert_eq!(
        result["output_dirs"],
        json!([{"remote": "/downloads/complete", "local": local_path, "readable": true}])
    );

    // A saved client: its secret is used when the body has none.
    let (_, created) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("SAB", fake.port)),
        ADMIN,
    )
    .await;
    let mut body = sab("SAB", fake.port);
    body.as_object_mut().unwrap().remove("secret");
    body["id"] = created["id"].clone();
    let (_, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-client-tests",
        Some(body.clone()),
        ADMIN,
    )
    .await;
    assert_eq!(result["ok"], true, "{result}");

    // Without a saved id the secret is empty: refused.
    body.as_object_mut().unwrap().remove("id");
    let (_, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-client-tests",
        Some(body),
        ADMIN,
    )
    .await;
    assert_eq!(result["ok"], false);
    assert_eq!(result["error"]["code"], "auth");
}

#[tokio::test]
async fn client_items_show_local_paths_and_failures() {
    let fake = FakeHttp::start(sab_responder).await;
    let (app, _db) = app().await;
    call(
        &app,
        Method::POST,
        "/api/v1/admin/remote-path-mappings",
        Some(json!({"host": "127.0.0.1", "remote_path": "/downloads/", "local_path": "/mnt/dl"})),
        ADMIN,
    )
    .await;
    let (_, created) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("SAB", fake.port)),
        ADMIN,
    )
    .await;
    let id = created["id"].as_str().unwrap();
    let (status, items) = call(
        &app,
        Method::GET,
        &format!("/api/v1/admin/download-clients/{id}/items"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{items}");
    let item = &items["items"][0];
    assert_eq!(item["id"], "n1");
    assert_eq!(item["status"], "completed");
    assert_eq!(item["output_path"], "/downloads/complete/Done");
    assert_eq!(item["local_path"], "/mnt/dl/complete/Done");

    let port = closed_port().await;
    let (_, down) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("Down", port)),
        ADMIN,
    )
    .await;
    let id = down["id"].as_str().unwrap();
    let (status, body) = call(
        &app,
        Method::GET,
        &format!("/api/v1/admin/download-clients/{id}/items"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(code(&body), "download_client_error");
    assert_eq!(body["error"]["details"]["reason"], "connect");

    let (status, _) = call(
        &app,
        Method::GET,
        "/api/v1/admin/download-clients/missing/items",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn remote_path_mappings_are_kept() {
    let (app, _db) = app().await;
    let uri = "/api/v1/admin/remote-path-mappings";
    let (status, created) = call(
        &app,
        Method::POST,
        uri,
        Some(json!({"host": " SAB.lan ", "remote_path": "/downloads/", "local_path": "/mnt/dl"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["host"], "SAB.lan");
    let id = created["id"].as_str().unwrap().to_string();

    // The same host (any case) and folder (with or without a slash) is taken.
    let (status, body) = call(
        &app,
        Method::POST,
        uri,
        Some(json!({"host": "sab.LAN", "remote_path": "/downloads", "local_path": "/elsewhere"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(code(&body), "path_mapping_taken");

    for (body, field) in [
        (
            json!({"host": "", "remote_path": "/a", "local_path": "/b"}),
            "host",
        ),
        (
            json!({"host": "h", "remote_path": "", "local_path": "/b"}),
            "remote_path",
        ),
        (
            json!({"host": "h", "remote_path": "/a", "local_path": "relative/b"}),
            "local_path",
        ),
    ] {
        let (status, answer) = call(&app, Method::POST, uri, Some(body.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(code(&answer), "invalid_path_mapping");
        assert_eq!(answer["error"]["details"]["field"], field);
    }

    let item = format!("{uri}/{id}");
    let (status, changed) = call(
        &app,
        Method::PUT,
        &item,
        Some(json!({"host": "sab.lan", "remote_path": "/data", "local_path": "/mnt/data"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed["remote_path"], "/data");
    let (_, list) = call(&app, Method::GET, uri, None, ADMIN).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    let (status, _) = call(&app, Method::DELETE, &item, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&app, Method::DELETE, &item, None, ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        &app,
        Method::PUT,
        &item,
        Some(json!({"host": "h", "remote_path": "/a", "local_path": "/b"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_release_search_shows_every_release_with_its_verdict() {
    let fake = FakeHttp::start(|seen: &Seen| match seen.q("t") {
        "caps" => ok(CAPS),
        _ => ok(r#"<rss><channel>
            <item><title>The.Movie.2021.1080p.WEB-DL.H.264-GRP</title><guid>g1</guid>
              <link>https://feed.example/get/1</link>
              <enclosure url="https://feed.example/get/1" length="4294967296"/></item>
            <item><title>The.Movie.2021.CAM-GRP</title><guid>g2</guid>
              <link>https://feed.example/get/2</link></item>
            </channel></rss>"#),
    })
    .await;
    let (app, db) = app().await;
    let profile: moss_release::Profile = serde_json::from_value(json!({
        "name": "HD",
        "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
        "cutoff": 0,
        "upgrade_allowed": false,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    }))
    .unwrap();
    crate::acquisition::quality::Store::new(db.db().clone())
        .create_profile("p1", &profile, Timestamp::now())
        .await
        .unwrap();
    call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(indexer("Feed", &fake.url())),
        ADMIN,
    )
    .await;

    let uri = "/api/v1/admin/release-searches";
    let (status, body) = call(
        &app,
        Method::POST,
        uri,
        Some(
            json!({"kind": "movie", "title": "The Movie", "year": 2021, "imdb_id": "tt0133093",
                    "runtime_minutes": 100, "profile_id": "p1"}),
        ),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["indexers_asked"], 1);
    assert_eq!(body["indexer_errors"], json!([]));
    let releases = body["releases"].as_array().unwrap();
    assert_eq!(releases.len(), 2);
    assert_eq!(
        releases[0]["title"],
        "The.Movie.2021.1080p.WEB-DL.H.264-GRP"
    );
    assert_eq!(releases[0]["accepted"], true);
    assert_eq!(releases[0]["rank"], 1);
    assert_eq!(releases[0]["quality"], "webdl-1080p");
    assert_eq!(releases[0]["protocol"], "usenet");
    assert_eq!(releases[0]["download_url"], "https://feed.example/get/1");
    assert_eq!(releases[0]["rejections"], json!([]));
    assert_eq!(releases[1]["accepted"], false);
    assert_eq!(releases[1]["rank"], Value::Null);
    assert_eq!(releases[1]["rejections"][0]["code"], "quality_not_allowed");

    let (status, body) = call(
        &app,
        Method::POST,
        uri,
        Some(json!({"kind": "movie", "title": "X", "profile_id": "nope"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["details"]["resource"], "profile");

    for (body, want_code, field) in [
        (
            json!({"kind": "film", "title": "X", "profile_id": "p1"}),
            "invalid_kind",
            "kind",
        ),
        (
            json!({"title": "X", "profile_id": "p1"}),
            "invalid_kind",
            "kind",
        ),
        (
            json!({"kind": "movie", "title": "X"}),
            "invalid_query",
            "profile_id",
        ),
        (
            json!({"kind": "movie", "profile_id": "p1"}),
            "invalid_query",
            "title",
        ),
        (
            json!({"kind": "text", "profile_id": "p1"}),
            "invalid_query",
            "title",
        ),
        (
            json!({"kind": "movie", "title": "X", "imdb_id": "nm123", "profile_id": "p1"}),
            "invalid_query",
            "imdb_id",
        ),
        (
            json!({"kind": "episode", "title": "X", "episode": 2, "profile_id": "p1"}),
            "invalid_query",
            "season",
        ),
        (
            json!({"kind": "movie", "title": "X", "runtime_minutes": 0, "profile_id": "p1"}),
            "invalid_query",
            "runtime_minutes",
        ),
    ] {
        let (status, answer) = call(&app, Method::POST, uri, Some(body.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(code(&answer), want_code, "{body}");
        assert_eq!(answer["error"]["details"]["field"], field, "{body}");
    }
}

#[tokio::test]
async fn the_same_release_from_two_indexers_is_listed_twice() {
    // Decided 2026-12-09 (night question 18): no merge across indexers; the
    // indexer tells the two apart. Both indexers here read one feed, as an
    // indexer and its Prowlarr feed would.
    let fake = FakeHttp::start(|seen: &Seen| match seen.q("t") {
        "caps" => ok(CAPS),
        _ => ok(r#"<rss><channel>
            <item><title>The.Movie.2021.1080p.WEB-DL.H.264-GRP</title><guid>g1</guid>
              <link>https://feed.example/get/1</link>
              <enclosure url="https://feed.example/get/1" length="4294967296"/></item>
            </channel></rss>"#),
    })
    .await;
    let (app, db) = app().await;
    let profile: moss_release::Profile = serde_json::from_value(json!({
        "name": "HD",
        "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
        "cutoff": 0,
        "upgrade_allowed": false,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    }))
    .unwrap();
    crate::acquisition::quality::Store::new(db.db().clone())
        .create_profile("p1", &profile, Timestamp::now())
        .await
        .unwrap();
    let mut ids = Vec::new();
    for name in ["Direct", "Prowlarr"] {
        let (status, made) = call(
            &app,
            Method::POST,
            "/api/v1/admin/indexers",
            Some(indexer(name, &fake.url())),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        ids.push(made["id"].as_str().unwrap().to_string());
    }

    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/release-searches",
        Some(json!({"kind": "movie", "title": "The Movie", "year": 2021,
                    "runtime_minutes": 100, "profile_id": "p1"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let releases = body["releases"].as_array().unwrap();
    assert_eq!(releases.len(), 2, "{body}");
    let mut seen: Vec<(String, String)> = releases
        .iter()
        .map(|r| {
            assert_eq!(r["title"], "The.Movie.2021.1080p.WEB-DL.H.264-GRP");
            assert_eq!(r["accepted"], true);
            (
                r["indexer_name"].as_str().unwrap().to_string(),
                r["indexer_id"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    seen.sort();
    assert_eq!(
        seen,
        [
            ("Direct".to_string(), ids[0].clone()),
            ("Prowlarr".to_string(), ids[1].clone()),
        ]
    );
}

#[tokio::test]
async fn grabs_are_sent_listed_and_refused() {
    let fake = FakeHttp::start(|seen: &Seen| match seen.path.as_str() {
        "/get/1" => ok(r#"<?xml version="1.0"?><nzb></nzb>"#),
        "/get/broken" => ok("<html>nope</html>"),
        _ => match seen.q("mode") {
            "addfile" => ok(r#"{"status": true, "nzo_ids": ["SABnzbd_nzo_9"]}"#),
            _ => ok("{}"),
        },
    })
    .await;
    let (app, _db) = app().await;
    let uri = "/api/v1/admin/grabs";
    // The indexer that listed the releases: its base URL is the fake, so its
    // links may reach it on loopback (`indexer::outbound`).
    let (status, made) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(indexer("Fake", &fake.url())),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let indexer_id = made["id"].as_str().unwrap().to_string();
    let release = |path: &str| {
        json!({"indexer_id": indexer_id, "title": "The.Movie.2021.1080p.WEB-DL-GRP", "guid": format!("g1{path}"),
               "protocol": "usenet", "download_url": format!("{}{path}", fake.url()),
               "size": 4294967296u64, "quality": "webdl-1080p"})
    };

    // No client yet.
    let (status, body) = call(&app, Method::POST, uri, Some(release("/get/1")), ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "no_download_client");
    assert_eq!(body["error"]["details"]["protocol"], "usenet");

    call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("SAB", fake.port)),
        ADMIN,
    )
    .await;
    let (status, grab) = call(&app, Method::POST, uri, Some(release("/get/1")), ADMIN).await;
    assert_eq!(status, StatusCode::CREATED, "{grab}");
    assert_eq!(grab["client_name"], "SAB");
    assert_eq!(grab["client_item_id"], "SABnzbd_nzo_9");
    assert_eq!(grab["state"], "grabbed");
    assert_eq!(grab["protocol"], "usenet");
    assert_eq!(grab["size"], 4294967296u64);
    assert_eq!(grab["quality"], "webdl-1080p");
    assert_eq!(
        grab["quality_name"], "WEBDL-1080p",
        "the name beside the key"
    );

    let (status, list) = call(&app, Method::GET, uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"][0]["id"], grab["id"]);
    assert_eq!(grab["custom_formats"], json!([]));
    assert_eq!(grab["languages"], json!([]));

    // The formats and languages a release was grabbed with are kept.
    let mut with_formats = release("/get/1");
    with_formats["guid"] = json!("g-formats");
    with_formats["custom_formats"] =
        json!([{"name": "x265", "score": -10}, {"name": "Remux", "score": 50}]);
    with_formats["languages"] = json!(["english", "French", "English"]);
    let (status, grab) = call(&app, Method::POST, uri, Some(with_formats), ADMIN).await;
    assert_eq!(status, StatusCode::CREATED, "{grab}");
    let formats = json!([{"name": "x265", "score": -10}, {"name": "Remux", "score": 50}]);
    assert_eq!(grab["custom_formats"], formats);
    assert_eq!(grab["languages"], json!(["English", "French"]));
    let (_, list) = call(&app, Method::GET, uri, None, ADMIN).await;
    let listed = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == grab["id"])
        .unwrap();
    assert_eq!(listed["custom_formats"], formats);
    assert_eq!(listed["languages"], json!(["English", "French"]));

    let (status, body) = call(&app, Method::POST, uri, Some(release("/get/broken")), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(code(&body), "indexer_error");

    for (body, field) in [
        (
            json!({"protocol": "usenet", "download_url": "https://x"}),
            "title",
        ),
        (
            json!({"title": "X", "protocol": "ftp", "download_url": "https://x"}),
            "protocol",
        ),
        (json!({"title": "X", "protocol": "usenet"}), "download_url"),
        (
            json!({"title": "X", "protocol": "usenet", "download_url": "ftp://x"}),
            "download_url",
        ),
        (
            json!({"title": "X", "protocol": "usenet", "magnet_url": "magnet:?xt=1"}),
            "magnet_url",
        ),
        (
            json!({"title": "X", "protocol": "usenet", "download_url": "https://x",
                   "languages": ["Klingon"]}),
            "languages",
        ),
        (
            json!({"title": "X", "protocol": "usenet", "download_url": "https://x",
                   "languages": vec!["English"; 21]}),
            "languages",
        ),
        (
            json!({"title": "X", "protocol": "usenet", "download_url": "https://x",
                   "custom_formats": [{"name": "", "score": 1}]}),
            "custom_formats",
        ),
        (
            json!({"title": "X", "protocol": "usenet", "download_url": "https://x",
                   "custom_formats": vec![json!({"name": "F", "score": 1}); 51]}),
            "custom_formats",
        ),
    ] {
        let (status, answer) = call(&app, Method::POST, uri, Some(body.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(code(&answer), "invalid_grab", "{body}");
        assert_eq!(answer["error"]["details"]["field"], field, "{body}");
    }
}

/// A fake SABnzbd that takes grabs and lists them as downloading until
/// they are deleted; it records every `mode=queue&name=delete`.
fn queue_sab() -> impl Fn(&Seen) -> moss_mock::http::Reply + Send + Sync + 'static {
    let deleted = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    move |seen: &Seen| {
        if seen.path.starts_with("/get/") {
            return ok(r#"<?xml version="1.0"?><nzb></nzb>"#);
        }
        match (seen.q("mode"), seen.q("name")) {
            ("addfile", _) => {
                let n = seen.body_text().matches("Release").count();
                ok(format!(
                    r#"{{"status": true, "nzo_ids": ["nzo_{}"]}}"#,
                    n.max(1)
                ))
            }
            ("queue", "delete") | ("history", "delete") => {
                deleted.lock().unwrap().push(seen.q("value").to_string());
                ok(r#"{"status": true}"#)
            }
            ("queue", _) => {
                let gone = deleted.lock().unwrap().clone();
                let slots: Vec<String> = ["nzo_1"]
                    .iter()
                    .filter(|id| !gone.iter().any(|g| g == *id))
                    .map(|id| {
                        format!(
                            r#"{{"nzo_id": "{id}", "filename": "Release", "cat": "kownip", "status": "Downloading",
                               "mb": "2048", "mbleft": "1024", "timeleft": "0:01:00"}}"#
                        )
                    })
                    .collect();
                ok(format!(
                    r#"{{"queue": {{"paused": false, "slots": [{}]}}}}"#,
                    slots.join(",")
                ))
            }
            ("history", _) => ok(r#"{"history": {"slots": []}}"#),
            _ => ok("{}"),
        }
    }
}

/// Which requests a [`Gate`] holds.
type Matcher = fn(&Seen) -> bool;

/// Holds the first request to the fake client that `matches` (set by
/// [`Gate::arm`]) until the test lets it go, so the test can commit a write
/// while the caller waits on the client.
#[derive(Default)]
struct Gate {
    armed: std::sync::atomic::AtomicBool,
    matches: std::sync::Mutex<Option<Matcher>>,
    reached: tokio::sync::Notify,
    go: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

/// A listing the poller reads (`mode=queue` or `mode=history`, not a
/// delete): a pass has read its grabs by then.
fn listing(seen: &Seen) -> bool {
    matches!(seen.q("mode"), "queue" | "history") && seen.q("name") != "delete"
}

/// A delete: a remove has read its grab by then.
fn client_delete(seen: &Seen) -> bool {
    seen.q("name") == "delete"
}

impl Gate {
    /// Arms the gate for requests that `matches`; sending on the returned
    /// channel opens it.
    fn arm(&self, matches: Matcher) -> std::sync::mpsc::Sender<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        *self.go.lock().unwrap() = Some(rx);
        *self.matches.lock().unwrap() = Some(matches);
        self.armed.store(true, std::sync::atomic::Ordering::SeqCst);
        tx
    }

    fn hold(&self, seen: &Seen) {
        let matches = *self.matches.lock().unwrap();
        if !matches.is_some_and(|m| m(seen))
            || !self.armed.swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let rx = self.go.lock().unwrap().take().unwrap();
        self.reached.notify_one();
        tokio::task::block_in_place(|| rx.recv().unwrap());
    }
}

/// A poller pass reads a downloading grab, an administrator removes it,
/// then the pass writes what the client said: the grab stays removed, and a
/// second remove is a conflict.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_poll_pass_cannot_undo_a_remove_it_raced() {
    let gate = std::sync::Arc::new(Gate::default());
    let respond = queue_sab();
    let fake = {
        let gate = std::sync::Arc::clone(&gate);
        // The reply is made before the hold, so it still lists the download
        // the administrator removes meanwhile.
        FakeHttp::start(move |seen: &Seen| {
            let reply = respond(seen);
            gate.hold(seen);
            reply
        })
        .await
    };
    let (app, db) = app().await;
    let (status, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("SAB", fake.port)),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let indexer_id = fake_indexer(&app, &fake).await;
    let release = json!({"indexer_id": indexer_id, "title": "Release", "guid": "g1",
                         "protocol": "usenet", "download_url": format!("{}/get/1", fake.url())});
    let (status, grab) = call(
        &app,
        Method::POST,
        "/api/v1/admin/grabs",
        Some(release),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{grab}");
    let id = grab["id"].as_str().unwrap().to_string();

    let grabs = crate::acquisition::grab::GrabStore::new(db.db().clone());
    let poller = crate::acquisition::poll::Poller::new(
        grabs.clone(),
        Store::new(db.db().clone()),
        crate::acquisition::blocklist::Blocklist::new(db.db().clone()),
        crate::acquisition::import::Importer::new(
            std::sync::Arc::new(crate::catalog::Store::new(db.db().clone())),
            crate::acquisition::naming::Store::new(db.db().clone()),
            crate::acquisition::quality::Store::new(db.db().clone()),
            None,
        ),
        crate::acquisition::poll::PollWaker::default(),
    );
    let go = gate.arm(listing);
    let pass = tokio::spawn(async move { poller.poll_once().await });
    // The pass has read the grab (`grabbed`) and waits on the client.
    gate.reached.notified().await;
    let uri = format!("/api/v1/admin/grabs/{id}?blocklist=true");
    let (status, body) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    go.send(()).unwrap();
    let report = pass.await.unwrap();
    assert!(report.client_errors.is_empty(), "{report:?}");

    let got = grabs.get(&id).await.unwrap().unwrap();
    assert_eq!(got.state, "removed");
    assert_eq!(got.message.as_deref(), Some("removed by an administrator"));
    let (status, body) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "grab_closed");
    assert_eq!(body["error"]["details"]["state"], "removed");
    let (_, blocked) = call(&app, Method::GET, "/api/v1/admin/blocklist", None, ADMIN).await;
    assert_eq!(
        blocked["items"].as_array().map(Vec::len),
        Some(1),
        "{blocked}"
    );
}

/// A grab whose import runs cannot be removed, and the client is not asked.
/// A remove claims the grab before it asks the client, so no import starts
/// while the client deletes the download. A client that fails leaves the
/// grab removed and the response says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remove_does_not_take_a_grab_whose_import_runs() {
    let gate = std::sync::Arc::new(Gate::default());
    let respond = queue_sab();
    let fake = {
        let gate = std::sync::Arc::clone(&gate);
        FakeHttp::start(move |seen: &Seen| {
            gate.hold(seen);
            respond(seen)
        })
        .await
    };
    let (app, db) = app().await;
    let (status, client) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("SAB", fake.port)),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let indexer_id = fake_indexer(&app, &fake).await;
    let release = json!({"indexer_id": indexer_id, "title": "Release", "guid": "g1",
                         "protocol": "usenet", "download_url": format!("{}/get/1", fake.url())});
    let (status, grab) = call(
        &app,
        Method::POST,
        "/api/v1/admin/grabs",
        Some(release),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{grab}");
    let id = grab["id"].as_str().unwrap().to_string();
    let grabs = crate::acquisition::grab::GrabStore::new(db.db().clone());
    let uri = format!("/api/v1/admin/grabs/{id}?blocklist=true");
    let deletes = || fake.seen().iter().filter(|s| client_delete(s)).count();
    let blocked = async || {
        let (_, blocked) = call(&app, Method::GET, "/api/v1/admin/blocklist", None, ADMIN).await;
        blocked["items"].as_array().map_or(0, Vec::len)
    };

    // Read `importing`: refused before the client is asked.
    grabs
        .put_state(&id, "importing", None, Timestamp::now())
        .await
        .unwrap();
    let (status, body) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "grab_closed");
    assert_eq!(body["error"]["details"]["state"], "importing");
    assert_eq!(deletes(), 0, "the client was not asked");
    assert_eq!(blocked().await, 0);

    // Read `completed`; while the client deletes the download, a poll pass
    // that read it `completed` tries to claim its import.
    grabs
        .put_state(&id, "completed", None, Timestamp::now())
        .await
        .unwrap();
    let go = gate.arm(client_delete);
    let remove = {
        let (app, uri) = (app.clone(), uri.clone());
        tokio::spawn(async move { call(&app, Method::DELETE, &uri, None, ADMIN).await })
    };
    gate.reached.notified().await;
    assert_eq!(grabs.get(&id).await.unwrap().unwrap().state, "removed");
    let claimed = grabs
        .transition(&id, &["completed"], "importing", None, Timestamp::now())
        .await
        .unwrap();
    assert!(!claimed, "no import starts under the client's delete");
    go.send(()).unwrap();
    let (status, body) = remove.await.unwrap();
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(deletes() > 0, "the client deleted the download");
    assert!(fake
        .seen()
        .iter()
        .filter(|s| client_delete(s))
        .all(|s| s.q("value") == "nzo_1"));
    assert_eq!(grabs.get(&id).await.unwrap().unwrap().state, "removed");
    assert_eq!(blocked().await, 1);

    // A client that cannot be reached: the grab stays removed, and the
    // response is the client error.
    let store = Store::new(db.db().clone());
    let client_id = client["id"].as_str().unwrap();
    let mut settings = store.get_client(client_id).await.unwrap().settings;
    settings.port = closed_port().await;
    store
        .update_client(client_id, &settings, None, Timestamp::now())
        .await
        .unwrap();
    grabs
        .put_state(&id, "downloading", None, Timestamp::now())
        .await
        .unwrap();
    let (status, body) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(code(&body), "download_client_error");
    assert_eq!(grabs.get(&id).await.unwrap().unwrap().state, "removed");
    let (status, body) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn the_queue_shows_live_progress_and_a_download_can_be_removed() {
    let fake = FakeHttp::start(queue_sab()).await;
    let (app, db) = app().await;
    let (_, client) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("SAB", fake.port)),
        ADMIN,
    )
    .await;
    let indexer_id = fake_indexer(&app, &fake).await;
    let release = json!({"indexer_id": indexer_id, "title": "Release", "guid": "g1",
                         "protocol": "usenet", "download_url": format!("{}/get/1", fake.url())});
    let (status, grab) = call(
        &app,
        Method::POST,
        "/api/v1/admin/grabs",
        Some(release),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{grab}");
    assert_eq!(grab["client_item_id"], "nzo_1");

    let (status, queue) = call(
        &app,
        Method::GET,
        "/api/v1/admin/download-queue",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{queue}");
    let entry = &queue["items"][0];
    assert_eq!(entry["id"], grab["id"]);
    assert_eq!(entry["client_error"], Value::Null);
    assert_eq!(entry["live"]["status"], "downloading");
    assert_eq!(entry["live"]["total_bytes"], 2048u64 * 1024 * 1024);
    assert_eq!(entry["live"]["remaining_bytes"], 1024u64 * 1024 * 1024);
    assert_eq!(entry["live"]["eta_seconds"], 60);
    assert_eq!(entry["can_pause"], true);

    // A grab whose import failed stays in the queue, with its message.
    let grabs = crate::acquisition::grab::GrabStore::new(db.db().clone());
    grabs
        .put_state(
            grab["id"].as_str().unwrap(),
            "import_failed",
            Some("import: no video file"),
            Timestamp::now(),
        )
        .await
        .unwrap();
    let (_, queue) = call(
        &app,
        Method::GET,
        "/api/v1/admin/download-queue",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(queue["items"][0]["state"], "import_failed", "{queue}");
    assert_eq!(queue["items"][0]["message"], "import: no video file");
    grabs
        .put_state(
            grab["id"].as_str().unwrap(),
            "downloading",
            None,
            Timestamp::now(),
        )
        .await
        .unwrap();

    // Remove it and block the release.
    let uri = format!(
        "/api/v1/admin/grabs/{}?blocklist=true",
        grab["id"].as_str().unwrap()
    );
    let (status, body) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(fake
        .seen()
        .iter()
        .any(|s| s.q("name") == "delete" && s.q("value") == "nzo_1"));
    let (_, queue) = call(
        &app,
        Method::GET,
        "/api/v1/admin/download-queue",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(queue["items"], json!([]));
    let (_, blocked) = call(&app, Method::GET, "/api/v1/admin/blocklist", None, ADMIN).await;
    assert_eq!(blocked["items"][0]["release_title"], "Release");
    assert_eq!(blocked["items"][0]["reason"], "removed by an administrator");
    let (_, history) = call(
        &app,
        Method::GET,
        "/api/v1/admin/grabs?state=removed",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(history["items"][0]["state"], "removed");

    // A download that is over cannot be removed again.
    let (status, body) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(code(&body), "grab_closed");
    let (status, _) = call(
        &app,
        Method::DELETE,
        "/api/v1/admin/grabs/nope",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A client that cannot be reached shows on its grabs.
    let store = Store::new(db.db().clone());
    let mut settings = store
        .get_client(client["id"].as_str().unwrap())
        .await
        .unwrap()
        .settings;
    settings.port = closed_port().await;
    store
        .update_client(
            client["id"].as_str().unwrap(),
            &settings,
            None,
            Timestamp::now(),
        )
        .await
        .unwrap();
    let grabs = crate::acquisition::grab::GrabStore::new(db.db().clone());
    let mut open = grabs
        .get(grab["id"].as_str().unwrap())
        .await
        .unwrap()
        .unwrap();
    open.id = "g-open".into();
    open.state = "downloading".into();
    grabs.insert(&open).await.unwrap();
    let (_, queue) = call(
        &app,
        Method::GET,
        "/api/v1/admin/download-queue",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(queue["items"][0]["live"], Value::Null);
    assert!(queue["items"][0]["client_error"].is_string(), "{queue}");
}

#[tokio::test]
async fn a_release_already_being_downloaded_is_refused() {
    let queue = queue_sab();
    let fake = FakeHttp::start(move |seen: &Seen| queue(seen)).await;
    let (app, db) = app().await;
    call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("SAB", fake.port)),
        ADMIN,
    )
    .await;
    let indexer_id = fake_indexer(&app, &fake).await;
    let release = json!({"indexer_id": indexer_id, "title": "Release", "guid": "g1",
                         "protocol": "usenet", "download_url": format!("{}/get/1", fake.url())});
    let post = || {
        call(
            &app,
            Method::POST,
            "/api/v1/admin/grabs",
            Some(release.clone()),
            ADMIN,
        )
    };
    let (status, first) = post().await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let (status, body) = post().await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "grab_exists");
    assert_eq!(body["error"]["details"]["grab_id"], first["id"]);

    // Once the first is over, the release can be grabbed again.
    let grabs = crate::acquisition::grab::GrabStore::new(db.db().clone());
    grabs
        .put_state(
            first["id"].as_str().unwrap(),
            "imported",
            None,
            Timestamp::now(),
        )
        .await
        .unwrap();
    let (status, body) = post().await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn a_download_pauses_and_resumes() {
    let queue = queue_sab();
    let fake = FakeHttp::start(move |seen: &Seen| match (seen.q("mode"), seen.q("name")) {
        ("queue", "pause") | ("queue", "resume") => ok(r#"{"status": true}"#),
        _ => queue(seen),
    })
    .await;
    let (app, db) = app().await;
    let (_, client) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(sab("SAB", fake.port)),
        ADMIN,
    )
    .await;
    let indexer_id = fake_indexer(&app, &fake).await;
    let release = json!({"indexer_id": indexer_id, "title": "Release", "guid": "g1",
                         "protocol": "usenet", "download_url": format!("{}/get/1", fake.url())});
    let (status, grab) = call(
        &app,
        Method::POST,
        "/api/v1/admin/grabs",
        Some(release),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{grab}");
    let id = grab["id"].as_str().unwrap().to_string();

    for verb in ["pause", "resume"] {
        let uri = format!("/api/v1/admin/grabs/{id}/{verb}");
        let (status, body) = call(&app, Method::POST, &uri, None, ADMIN).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{verb}: {body}");
        assert!(
            fake.seen()
                .iter()
                .any(|s| s.q("name") == verb && s.q("value") == "nzo_1"),
            "{verb}"
        );
        let (status, _) = call(&app, Method::POST, &uri, None, Some(false)).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{verb} needs an administrator"
        );
    }
    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/grabs/nope/pause",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // A blackhole cannot pause, and neither can a grab whose client was
    // deleted (its client id is gone).
    let watch = tempfile::tempdir().unwrap();
    let done = tempfile::tempdir().unwrap();
    let (_, hole) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(json!({"name": "Hole", "kind": "torrent_blackhole",
                    "watch_folder": watch.path().to_str().unwrap(),
                    "completed_folder": done.path().to_str().unwrap()})),
        ADMIN,
    )
    .await;
    let grabs = crate::acquisition::grab::GrabStore::new(db.db().clone());
    let record = grabs.get(&id).await.unwrap().unwrap();
    for (grab_id, client_id) in [
        ("g-hole", Some(hole["id"].as_str().unwrap().to_string())),
        ("g-none", None),
    ] {
        let mut other = record.clone();
        other.id = grab_id.into();
        other.client_id = client_id;
        grabs.insert(&other).await.unwrap();
        let uri = format!("/api/v1/admin/grabs/{grab_id}/pause");
        let (status, body) = call(&app, Method::POST, &uri, None, ADMIN).await;
        assert_eq!(status, StatusCode::CONFLICT, "{grab_id}: {body}");
        assert_eq!(code(&body), "pause_unsupported", "{grab_id}");
    }
    let (_, queue) = call(
        &app,
        Method::GET,
        "/api/v1/admin/download-queue",
        None,
        ADMIN,
    )
    .await;
    for entry in queue["items"].as_array().unwrap() {
        let expect = entry["id"] == id.as_str();
        assert_eq!(entry["can_pause"], expect, "{entry}");
    }

    // A client that cannot be reached is a client error.
    let store = Store::new(db.db().clone());
    let client_id = client["id"].as_str().unwrap();
    let mut settings = store.get_client(client_id).await.unwrap().settings;
    settings.port = closed_port().await;
    store
        .update_client(client_id, &settings, None, Timestamp::now())
        .await
        .unwrap();
    let uri = format!("/api/v1/admin/grabs/{id}/resume");
    let (status, body) = call(&app, Method::POST, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(code(&body), "download_client_error");
    assert_eq!(body["error"]["details"]["reason"], "connect", "{body}");

    // A download that is over is closed.
    grabs
        .put_state(&id, "removed", None, Timestamp::now())
        .await
        .unwrap();
    let uri = format!("/api/v1/admin/grabs/{id}/pause");
    let (status, body) = call(&app, Method::POST, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "grab_closed");
    assert_eq!(body["error"]["details"]["state"], "removed");
}

#[tokio::test]
async fn a_failed_import_can_be_retried_or_removed() {
    let (app, db) = app().await;
    let grabs = crate::acquisition::grab::GrabStore::new(db.db().clone());
    for (id, state) in [("g-failed", "import_failed"), ("g-done", "imported")] {
        let now = Timestamp::now();
        grabs
            .insert(&crate::acquisition::grab::GrabRecord {
                custom_formats: Vec::new(),
                languages: Vec::new(),
                id: id.into(),
                client_id: None,
                client_name: "SAB".into(),
                client_item_id: format!("nzo_{id}"),
                protocol: moss_release::Protocol::Usenet,
                indexer_id: None,
                release_title: format!("Release.{id}"),
                guid: format!("guid-{id}"),
                info_hash: None,
                size: None,
                quality: None,
                target: None,
                state: state.to_string(),
                message: Some("import: no video file".into()),
                created_at: now,
                updated_at: now,
                request_id: None,
            })
            .await
            .unwrap();
    }
    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/grabs/g-done/import",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "grab_closed");
    assert_eq!(body["error"]["details"]["state"], "imported");
    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/grabs/nope/import",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/grabs/g-failed/import",
        None,
        Some(false),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/grabs/g-failed/import",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["state"], "completed");
    assert_eq!(body["message"], Value::Null);
    let stored = grabs.get("g-failed").await.unwrap().unwrap();
    assert_eq!(stored.state, "completed");

    // A grab whose import failed can be removed.
    grabs
        .put_state("g-failed", "import_failed", Some("x"), Timestamp::now())
        .await
        .unwrap();
    let (status, body) = call(
        &app,
        Method::DELETE,
        "/api/v1/admin/grabs/g-failed",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stored = grabs.get("g-failed").await.unwrap().unwrap();
    assert_eq!(stored.state, "removed");
}

/// Records the `removed` events the handler sends.
#[derive(Default)]
struct Removals(std::sync::Mutex<Vec<(String, bool)>>);

#[async_trait::async_trait]
impl crate::acquisition::poll::GrabEvents for Removals {
    async fn imported(&self, _grab_id: &str) {}
    async fn failed(&self, _grab_id: &str, _reason: &str, _research: bool, _transient: bool) {}
    async fn removed(&self, grab_id: &str, blocked: bool) {
        self.0.lock().unwrap().push((grab_id.to_string(), blocked));
    }
}

#[tokio::test]
async fn deleting_a_grab_tells_the_listeners_whether_it_was_blocked() {
    let db = dbtest::open_test_db().await;
    let events = std::sync::Arc::new(Removals::default());
    let mut mux = api::Mux::new();
    Handler::new(
        Store::new(db.db().clone()),
        crate::acquisition::quality::Store::new(db.db().clone()),
        crate::acquisition::poll::PollWaker::default(),
    )
    .with_events(events.clone())
    .routes(&mut mux);
    let app = mux.router();
    let grabs = crate::acquisition::grab::GrabStore::new(db.db().clone());
    for id in ["g1", "g2"] {
        let now = Timestamp::now();
        grabs
            .insert(&crate::acquisition::grab::GrabRecord {
                custom_formats: Vec::new(),
                languages: Vec::new(),
                id: id.into(),
                client_id: None,
                client_name: "SAB".into(),
                client_item_id: format!("nzo_{id}"),
                protocol: moss_release::Protocol::Usenet,
                indexer_id: None,
                release_title: format!("Release.{id}"),
                guid: format!("guid-{id}"),
                info_hash: None,
                size: None,
                quality: None,
                target: None,
                state: "downloading".into(),
                message: None,
                created_at: now,
                updated_at: now,
                request_id: None,
            })
            .await
            .unwrap();
    }
    for uri in [
        "/api/v1/admin/grabs/g1?blocklist=true",
        "/api/v1/admin/grabs/g2",
    ] {
        let (status, body) = call(&app, Method::DELETE, uri, None, ADMIN).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
    assert_eq!(
        *events.0.lock().unwrap(),
        [("g1".to_string(), true), ("g2".to_string(), false)]
    );
}

#[tokio::test]
async fn client_on_import_failure() {
    let (app, _db) = app().await;
    let post = |body: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/v1/admin/download-clients",
                Some(body),
                ADMIN,
            )
            .await
        }
    };
    let qb = json!({"name": "Q", "kind": "qbittorrent", "host": "127.0.0.1"});
    let (status, created) = post(qb.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["on_import_failure"], "wait");
    assert_eq!(created["redownload_failed"], true);

    let mut body = qb.clone();
    body["name"] = json!("Q2");
    body["on_import_failure"] = json!("research");
    let (status, created) = post(body).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["on_import_failure"], "research");

    let mut body = qb;
    body["name"] = json!("Q3");
    body["on_import_failure"] = json!("bogus");
    let (status, answer) = post(body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(code(&answer), "invalid_download_client");
    assert_eq!(answer["error"]["details"]["field"], "on_import_failure");
    assert_eq!(
        answer["error"]["details"]["allowed"],
        json!(["wait", "research"])
    );

    let mut body = json!({"name": "Q4", "kind": "qbittorrent", "host": "127.0.0.1"});
    body["redownload_failed"] = json!(false);
    let (status, created) = post(body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["redownload_failed"], false);
    body["name"] = json!("Q5");
    body["redownload_failed"] = json!("yes");
    let (status, answer) = post(body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
}

#[tokio::test]
async fn the_grab_history_pages_and_filters() {
    let (app, db) = app().await;
    let grabs = crate::acquisition::grab::GrabStore::new(db.db().clone());
    let states = ["imported", "failed", "downloading", "imported", "lost"];
    for (n, state) in states.iter().enumerate() {
        let at = Timestamp(1_700_000_000_000 + n as i64 * 1000);
        grabs
            .insert(&crate::acquisition::grab::GrabRecord {
                custom_formats: Vec::new(),
                languages: Vec::new(),
                id: format!("g{n}"),
                client_id: None,
                client_name: "SAB".into(),
                client_item_id: format!("nzo_{n}"),
                protocol: moss_release::Protocol::Usenet,
                indexer_id: None,
                release_title: format!("Release.{n}"),
                guid: format!("guid-{n}"),
                info_hash: None,
                size: None,
                quality: None,
                target: None,
                state: state.to_string(),
                message: None,
                created_at: at,
                updated_at: at,
                // g0, g2 and g3 are request r1's.
                request_id: [0, 2, 3].contains(&n).then(|| "r1".to_string()),
            })
            .await
            .unwrap();
    }
    let uri = "/api/v1/admin/grabs?state=imported,failed,lost&limit=2";
    let (status, first) = call(&app, Method::GET, uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let ids = |v: &Value| -> Vec<String> {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(&first), ["g4", "g3"]);
    let cursor = first["next_cursor"].as_str().unwrap();
    let (_, second) = call(
        &app,
        Method::GET,
        &format!("{uri}&cursor={cursor}"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(ids(&second), ["g1", "g0"]);
    assert_eq!(second["next_cursor"], Value::Null);

    let (_, all) = call(&app, Method::GET, "/api/v1/admin/grabs", None, ADMIN).await;
    assert_eq!(all["items"].as_array().unwrap().len(), 5);
    assert_eq!(all["items"][0]["request_id"], Value::Null);
    assert_eq!(all["items"][1]["request_id"], "r1");

    // One request's grabs: every state without `state`, else those states.
    let (status, of_request) = call(
        &app,
        Method::GET,
        "/api/v1/admin/grabs?request=r1",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{of_request}");
    assert_eq!(ids(&of_request), ["g3", "g2", "g0"]);
    let (_, imported) = call(
        &app,
        Method::GET,
        "/api/v1/admin/grabs?request=r1&state=imported",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(ids(&imported), ["g3", "g0"]);
    let (_, none) = call(
        &app,
        Method::GET,
        "/api/v1/admin/grabs?request=other",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(ids(&none), Vec::<String>::new());

    // One grab by its id, in any state.
    let (status, one) = call(&app, Method::GET, "/api/v1/admin/grabs/g0", None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["id"], "g0");
    assert_eq!(one["state"], "imported");
    assert_eq!(one["request_id"], "r1");
    let (status, _) = call(&app, Method::GET, "/api/v1/admin/grabs/nope", None, ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    for (query, want) in [
        ("state=done", "invalid_state"),
        ("limit=0", "invalid_limit"),
        ("limit=501", "invalid_limit"),
        ("cursor=not-a-cursor", "invalid_cursor"),
    ] {
        let (status, body) = call(
            &app,
            Method::GET,
            &format!("/api/v1/admin/grabs?{query}"),
            None,
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(code(&body), want, "{query}");
    }
}

#[tokio::test]
async fn a_blackhole_needs_two_absolute_folders_and_no_host() {
    let (app, _db) = app().await;
    let uri = "/api/v1/admin/download-clients";
    let watch = tempfile::tempdir().unwrap();
    let done = tempfile::tempdir().unwrap();
    let (status, created) = call(
        &app,
        Method::POST,
        uri,
        Some(json!({"name": "Hole", "kind": "torrent_blackhole",
                    "watch_folder": watch.path().to_str().unwrap(),
                    "completed_folder": done.path().to_str().unwrap()})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["protocol"], "torrent");
    assert_eq!(created["host"], "");
    assert_eq!(created["completed_folder"], done.path().to_str().unwrap());

    let (_, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-client-tests",
        Some(json!({"name": "Hole", "kind": "torrent_blackhole",
                    "watch_folder": watch.path().to_str().unwrap(),
                    "completed_folder": done.path().to_str().unwrap()})),
        ADMIN,
    )
    .await;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["output_dirs"][0]["readable"], true);

    for (body, field) in [
        (
            json!({"name": "A", "kind": "usenet_blackhole", "completed_folder": "/x"}),
            "watch_folder",
        ),
        (
            json!({"name": "A", "kind": "usenet_blackhole", "watch_folder": "rel", "completed_folder": "/x"}),
            "watch_folder",
        ),
        (
            json!({"name": "A", "kind": "usenet_blackhole", "watch_folder": "/w"}),
            "completed_folder",
        ),
        (json!({"name": "A", "kind": "nzbget"}), "host"),
    ] {
        let (status, answer) = call(&app, Method::POST, uri, Some(body.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer["error"]["details"]["field"], field, "{body}");
    }
}

#[tokio::test]
async fn a_library_default_profile_is_kept() {
    let (app, db) = app().await;
    db.db()
        .query(
            "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind("lib1")
        .bind("Films")
        .bind("movies")
        .bind("/films")
        .bind(0i64)
        .execute(db.db())
        .await
        .unwrap();
    let profile: moss_release::Profile = serde_json::from_value(json!({
        "name": "HD",
        "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
        "cutoff": 0,
        "upgrade_allowed": false,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    }))
    .unwrap();
    crate::acquisition::quality::Store::new(db.db().clone())
        .create_profile("p1", &profile, Timestamp::now())
        .await
        .unwrap();
    let uri = "/api/v1/admin/libraries/lib1/quality-profile";
    let (status, body) = call(&app, Method::GET, uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["profile_id"], Value::Null);

    let (status, body) = call(
        &app,
        Method::PUT,
        uri,
        Some(json!({"profile_id": "p1"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = call(&app, Method::GET, uri, None, ADMIN).await;
    assert_eq!(body["profile_id"], "p1");
    let (status, all) = call(
        &app,
        Method::GET,
        "/api/v1/admin/library-profiles",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        all["items"],
        json!([{"library_id": "lib1", "profile_id": "p1"}])
    );

    let (status, _) = call(
        &app,
        Method::PUT,
        uri,
        Some(json!({"profile_id": "nope"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        &app,
        Method::PUT,
        "/api/v1/admin/libraries/nope/quality-profile",
        Some(json!({"profile_id": "p1"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for method in [Method::GET, Method::DELETE] {
        let uri = "/api/v1/admin/libraries/nope/quality-profile";
        let (status, body) = call(&app, method, uri, None, ADMIN).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }
    let (status, body) = call(&app, Method::PUT, uri, Some(json!({})), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, _) = call(&app, Method::DELETE, uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = call(&app, Method::GET, uri, None, ADMIN).await;
    assert_eq!(body["profile_id"], Value::Null);
}

#[tokio::test]
async fn usenet_client_connections() {
    let (app, _db) = app().await;
    let post = |body: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/v1/admin/download-clients",
                Some(body),
                ADMIN,
            )
            .await
        }
    };
    let usenet = |name: &str| {
        json!({"name": name, "kind": "usenet", "host": "news.example", "port": 563,
               "use_tls": true, "username": "u", "secret": "p"})
    };

    // Left out, the engine's default.
    let (status, created) = post(usenet("U1")).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["connections"], 8);

    // Set on create, changed on replace.
    let mut body = usenet("U2");
    body["connections"] = json!(40);
    let (status, created) = post(body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["connections"], 40);
    let uri = format!(
        "/api/v1/admin/download-clients/{}",
        created["id"].as_str().unwrap()
    );
    body["connections"] = json!(60);
    let (status, changed) = call(&app, Method::PUT, &uri, Some(body), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["connections"], 60);

    // Out of range.
    for n in [0, 101] {
        let mut body = usenet("U3");
        body["connections"] = json!(n);
        let (status, answer) = post(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{n}: {answer}");
        assert_eq!(code(&answer), "invalid_download_client");
        assert_eq!(answer["error"]["details"]["field"], "connections");
    }

    // Other kinds refuse it.
    let sab = json!({"name": "S", "kind": "sabnzbd", "host": "sab.lan", "secret": "k"});
    let mut body = sab.clone();
    body["connections"] = json!(10);
    let (status, answer) = post(body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(code(&answer), "invalid_download_client");
    assert_eq!(answer["error"]["details"]["field"], "connections");
    let (status, created) = post(sab).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["connections"], Value::Null);
}

#[tokio::test]
async fn usenet_client_fast_start_settings() {
    use crate::download::fast_start::{GB, MIB};
    let (app, _db) = app().await;
    let post = |body: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/v1/admin/download-clients",
                Some(body),
                ADMIN,
            )
            .await
        }
    };
    let usenet = |name: &str| {
        json!({"name": name, "kind": "usenet", "host": "news.example", "port": 563,
               "use_tls": true, "username": "u", "secret": "p"})
    };

    // Left out, the defaults.
    let (status, created) = post(usenet("F1")).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let defaults = json!({
        "fast_start": true,
        "fast_start_bytes": 20 * GB,
        "fast_start_head_bytes": 32 * MIB,
        "fast_start_tail_bytes": 2 * MIB,
        "fast_start_max_age_days": 0,
        "prefetch_continue": true,
        "prefetch_next_episode": true,
        "prefetch_hover": true,
        "prefetch_title_open": true,
        "prefetch_connections": 2,
        "prefetch_hover_dwell_ms": 500,
        "prefetch_per_minute": 30,
        "idle_connections": 2,
    });
    for (field, value) in defaults.as_object().unwrap() {
        assert_eq!(&created[field], value, "{field}");
    }

    // Set on create, changed on replace, read back.
    let mut body = usenet("F2");
    let set = json!({
        "fast_start": false,
        "fast_start_bytes": 2 * GB,
        "fast_start_head_bytes": 64 * MIB,
        "fast_start_tail_bytes": 0,
        "fast_start_max_age_days": 30,
        "prefetch_continue": false,
        "prefetch_next_episode": false,
        "prefetch_hover": false,
        "prefetch_title_open": false,
        "prefetch_connections": 7,
        "prefetch_hover_dwell_ms": 0,
        "prefetch_per_minute": 300,
        "idle_connections": 8,
    });
    for (field, value) in set.as_object().unwrap() {
        body[field] = value.clone();
    }
    let (status, created) = post(body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    for (field, value) in set.as_object().unwrap() {
        assert_eq!(&created[field], value, "{field}");
    }
    let uri = format!(
        "/api/v1/admin/download-clients/{}",
        created["id"].as_str().unwrap()
    );
    body["fast_start_head_bytes"] = json!(4 * MIB);
    let (status, changed) = call(&app, Method::PUT, &uri, Some(body), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["fast_start_head_bytes"], 4 * MIB);
    let (status, got) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["fast_start_head_bytes"], 4 * MIB);
    assert_eq!(got["prefetch_connections"], 7);

    // Each bound, just outside (8 connections, the default).
    let outside: [(&str, Value); 13] = [
        ("fast_start_bytes", json!(GB - 1)),
        ("fast_start_head_bytes", json!(4 * MIB - 1)),
        ("fast_start_head_bytes", json!(256 * MIB + 1)),
        ("fast_start_tail_bytes", json!(-1)),
        ("fast_start_tail_bytes", json!(32 * MIB + 1)),
        ("fast_start_max_age_days", json!(366)),
        ("prefetch_connections", json!(0)),
        ("prefetch_connections", json!(8)),
        ("prefetch_hover_dwell_ms", json!(3001)),
        ("prefetch_per_minute", json!(0)),
        ("prefetch_per_minute", json!(301)),
        ("idle_connections", json!(-1)),
        ("idle_connections", json!(9)),
    ];
    for (field, value) in outside {
        let mut body = usenet("F3");
        body[field] = value.clone();
        let (status, answer) = post(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field} {value}: {answer}");
        assert_eq!(code(&answer), "invalid_download_client");
        assert_eq!(answer["error"]["details"]["field"], field);
    }
    // And on the bounds.
    let inside: [(&str, Value); 8] = [
        ("fast_start_head_bytes", json!(256 * MIB)),
        ("fast_start_tail_bytes", json!(32 * MIB)),
        ("fast_start_max_age_days", json!(365)),
        ("prefetch_connections", json!(1)),
        ("prefetch_hover_dwell_ms", json!(3000)),
        ("prefetch_per_minute", json!(1)),
        ("idle_connections", json!(0)),
        ("fast_start", json!(true)),
    ];
    for (i, (field, value)) in inside.into_iter().enumerate() {
        let mut body = usenet(&format!("F4-{i}"));
        body[field] = value.clone();
        let (status, answer) = post(body).await;
        assert_eq!(status, StatusCode::CREATED, "{field} {value}: {answer}");
        assert_eq!(answer[field], value, "{field}");
    }

    // The connection bounds follow the client's connections.
    let mut body = usenet("F5");
    body["connections"] = json!(3);
    body["prefetch_connections"] = json!(3);
    let (status, answer) = post(body.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["details"]["field"], "prefetch_connections");
    body["prefetch_connections"] = json!(2);
    body["idle_connections"] = json!(4);
    let (status, answer) = post(body.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["details"]["field"], "idle_connections");
    body["idle_connections"] = json!(3);
    let (status, answer) = post(body).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    // Left out with 2 connections, the defaults shrink to fit.
    let mut body = usenet("F6");
    body["connections"] = json!(2);
    let (status, answer) = post(body).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["prefetch_connections"], 1);
    assert_eq!(answer["idle_connections"], 2);

    // Other kinds refuse each field and show null.
    let sab = json!({"name": "S", "kind": "sabnzbd", "host": "sab.lan", "secret": "k"});
    for field in defaults.as_object().unwrap().keys() {
        let mut body = sab.clone();
        body[field] = defaults[field].clone();
        let (status, answer) = post(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {answer}");
        assert_eq!(answer["error"]["details"]["field"], field.as_str());
        assert!(answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("only for the usenet kind"));
    }
    let (status, created) = post(sab).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    for field in defaults.as_object().unwrap().keys() {
        assert_eq!(created[field], Value::Null, "{field}");
    }
}

#[test]
fn fast_start_budget_is_bounded_by_the_data_volume() {
    use crate::acquisition::clients::model::{check_fast_start, FastStartInput};
    use crate::download::fast_start::GB;
    const CODE: ErrorCode = ErrorCode::InvalidDownloadClient;
    let budget = |bytes: i64, ceiling: Option<u64>| {
        let input = FastStartInput {
            fast_start_bytes: Some(bytes),
            ..Default::default()
        };
        check_fast_start(CODE, true, 8, &input, || ceiling)
    };
    let ten = Some(10 * GB);
    assert_eq!(
        budget(10 * GB as i64, ten).unwrap().fast_start_bytes,
        Some(10 * GB)
    );
    let err = budget(10 * GB as i64 + 1, ten).unwrap_err();
    assert!(format!("{err:?}").contains("fast_start_bytes"), "{err:?}");
    // Less room than the smallest budget: no budget fits.
    assert!(budget(GB as i64, Some(GB - 1)).is_err());
    // An unknown volume bounds nothing.
    assert!(budget(500 * GB as i64, None).is_ok());
    // A budget left out is not checked against the volume.
    let fields = check_fast_start(CODE, true, 8, &FastStartInput::default(), || {
        panic!("the volume is asked only for a sent budget")
    })
    .unwrap();
    assert_eq!(fields.fast_start_bytes, Some(20 * GB));
}

#[test]
fn a_stored_client_without_fast_start_fields_takes_the_defaults() {
    let stored = json!({
        "name": "U", "kind": "usenet", "host": "news.example", "port": 563,
        "use_tls": true, "url_base": "", "username": "u", "category": "kownip",
        "priority": 1, "enabled": true, "remove_completed": true, "remove_failed": true,
        "connections": 4
    });
    let settings: ClientSettings = serde_json::from_value(stored).unwrap();
    assert_eq!(
        settings.fast_start,
        crate::acquisition::clients::model::FastStartFields::default()
    );
    assert_eq!(
        settings.fast_start_settings(),
        crate::download::fast_start::Settings::default()
    );
    let connection = settings.connection(&moss_platform::secrets::Secret::default());
    assert_eq!(
        connection.fast_start,
        crate::download::fast_start::Settings::default()
    );
    // Stored with values, they round trip flat.
    let mut with = settings.clone();
    with.fast_start.fast_start_head_bytes = Some(8 << 20);
    let text = serde_json::to_value(&with).unwrap();
    assert_eq!(text["fast_start_head_bytes"], 8 << 20);
    let back: ClientSettings = serde_json::from_value(text).unwrap();
    assert_eq!(back, with);
    assert_eq!(back.fast_start_settings().fast_start_head_bytes, 8 << 20);
}

#[tokio::test]
async fn usenet_client_verify() {
    let (app, db) = app().await;
    let post = |body: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/v1/admin/download-clients",
                Some(body),
                ADMIN,
            )
            .await
        }
    };
    let usenet = |name: &str| {
        json!({"name": name, "kind": "usenet", "host": "news.example", "port": 563,
               "use_tls": true, "username": "u", "secret": "p"})
    };

    // Left out: full.
    let (status, created) = post(usenet("U1")).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["verify"], "full");
    let uri = format!(
        "/api/v1/admin/download-clients/{}",
        created["id"].as_str().unwrap()
    );

    // Set to sample on replace.
    let mut body = usenet("U1");
    body["verify"] = json!("sample");
    let (status, changed) = call(&app, Method::PUT, &uri, Some(body), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["verify"], "sample");

    // A client saved before the setting shows (and works as) full.
    let id = created["id"].as_str().unwrap();
    let row = db
        .db()
        .query("SELECT body FROM download_clients WHERE id = ?")
        .bind(id)
        .fetch_one(db.db())
        .await
        .unwrap();
    let mut stored: Value = serde_json::from_str(&row.get::<String>("body").unwrap()).unwrap();
    stored.as_object_mut().unwrap().remove("verify");
    db.db()
        .query("UPDATE download_clients SET body = ? WHERE id = ?")
        .bind(stored.to_string())
        .bind(id)
        .execute(db.db())
        .await
        .unwrap();
    let (status, old) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{old}");
    assert_eq!(old["verify"], "full");

    // Unknown values.
    for v in [json!("half"), json!(""), json!("FULL ")] {
        let mut body = usenet("U2");
        body["verify"] = v.clone();
        let (status, answer) = post(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}: {answer}");
        assert_eq!(code(&answer), "invalid_download_client", "{v}: {answer}");
    }
    let mut body = usenet("U2");
    body["verify"] = json!("half");
    let (_, answer) = post(body).await;
    assert_eq!(answer["error"]["details"]["field"], "verify");
    assert_eq!(
        answer["error"]["details"]["allowed"],
        json!(["full", "sample"])
    );

    // Other kinds refuse it, and show null.
    let sab = json!({"name": "S", "kind": "sabnzbd", "host": "sab.lan", "secret": "k"});
    let mut body = sab.clone();
    body["verify"] = json!("full");
    let (status, answer) = post(body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["details"]["field"], "verify");
    let (status, created) = post(sab).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["verify"], Value::Null);
}

#[tokio::test]
async fn usenet_client_on_unhealthy() {
    let (app, db) = app().await;
    let post = |body: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/v1/admin/download-clients",
                Some(body),
                ADMIN,
            )
            .await
        }
    };
    let usenet = |name: &str| {
        json!({"name": name, "kind": "usenet", "host": "news.example", "port": 563,
               "use_tls": true, "username": "u", "secret": "p"})
    };

    // Left out: research.
    let (status, created) = post(usenet("U1")).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["on_unhealthy"], "research");
    let id = created["id"].as_str().unwrap().to_string();
    let uri = format!("/api/v1/admin/download-clients/{id}");

    for v in ["remove", "nothing", "research"] {
        let mut body = usenet("U1");
        body["on_unhealthy"] = json!(v);
        let (status, changed) = call(&app, Method::PUT, &uri, Some(body), ADMIN).await;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert_eq!(changed["on_unhealthy"], v);
    }

    // A client saved before the setting shows research.
    let row = db
        .db()
        .query("SELECT body FROM download_clients WHERE id = ?")
        .bind(id.as_str())
        .fetch_one(db.db())
        .await
        .unwrap();
    let mut stored: Value = serde_json::from_str(&row.get::<String>("body").unwrap()).unwrap();
    stored.as_object_mut().unwrap().remove("on_unhealthy");
    db.db()
        .query("UPDATE download_clients SET body = ? WHERE id = ?")
        .bind(stored.to_string())
        .bind(id.as_str())
        .execute(db.db())
        .await
        .unwrap();
    let (status, old) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{old}");
    assert_eq!(old["on_unhealthy"], "research");

    // Unknown values.
    for v in [json!("delete"), json!(""), json!("Remove")] {
        let mut body = usenet("U2");
        body["on_unhealthy"] = v.clone();
        let (status, answer) = post(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}: {answer}");
        assert_eq!(code(&answer), "invalid_download_client", "{v}: {answer}");
        assert_eq!(answer["error"]["details"]["field"], "on_unhealthy");
    }
    let mut body = usenet("U2");
    body["on_unhealthy"] = json!("delete");
    let (_, answer) = post(body).await;
    assert_eq!(
        answer["error"]["details"]["allowed"],
        json!(["research", "remove", "nothing"])
    );

    // Other kinds refuse it, and show null.
    let sab = json!({"name": "S", "kind": "sabnzbd", "host": "sab.lan", "secret": "k"});
    let mut body = sab.clone();
    body["on_unhealthy"] = json!("remove");
    let (status, answer) = post(body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["details"]["field"], "on_unhealthy");
    let (status, created) = post(sab).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["on_unhealthy"], Value::Null);
}

#[tokio::test]
async fn usenet_client_repair() {
    let (app, db) = app().await;
    let post = |body: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/v1/admin/download-clients",
                Some(body),
                ADMIN,
            )
            .await
        }
    };
    let usenet = |name: &str| {
        json!({"name": name, "kind": "usenet", "host": "news.example", "port": 563,
               "use_tls": true, "username": "u", "secret": "p"})
    };

    // Left out: on.
    let (status, created) = post(usenet("U1")).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["repair"], "on");
    let id = created["id"].as_str().unwrap().to_string();
    let uri = format!("/api/v1/admin/download-clients/{id}");
    for v in ["off", "on"] {
        let mut body = usenet("U1");
        body["repair"] = json!(v);
        let (status, changed) = call(&app, Method::PUT, &uri, Some(body), ADMIN).await;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert_eq!(changed["repair"], v);
    }

    // A client saved before the setting shows on.
    let row = db
        .db()
        .query("SELECT body FROM download_clients WHERE id = ?")
        .bind(id.as_str())
        .fetch_one(db.db())
        .await
        .unwrap();
    let mut stored: Value = serde_json::from_str(&row.get::<String>("body").unwrap()).unwrap();
    stored.as_object_mut().unwrap().remove("repair");
    db.db()
        .query("UPDATE download_clients SET body = ? WHERE id = ?")
        .bind(stored.to_string())
        .bind(id.as_str())
        .execute(db.db())
        .await
        .unwrap();
    let (status, old) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{old}");
    assert_eq!(old["repair"], "on");

    // Unknown values.
    for v in [json!("yes"), json!(""), json!("On")] {
        let mut body = usenet("U2");
        body["repair"] = v.clone();
        let (status, answer) = post(body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}: {answer}");
        assert_eq!(
            answer["error"]["details"]["field"], "repair",
            "{v}: {answer}"
        );
    }
    let mut body = usenet("U2");
    body["repair"] = json!("yes");
    let (_, answer) = post(body).await;
    assert_eq!(code(&answer), "invalid_download_client", "{answer}");
    assert_eq!(answer["error"]["details"]["allowed"], json!(["on", "off"]));

    // Other kinds refuse it, and show null.
    let sab = json!({"name": "S", "kind": "sabnzbd", "host": "sab.lan", "secret": "k"});
    let mut body = sab.clone();
    body["repair"] = json!("off");
    let (status, answer) = post(body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["details"]["field"], "repair");
    let (status, created) = post(sab).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["repair"], Value::Null);
}

#[tokio::test]
async fn a_usenet_provider_change_resets_suspect_and_inconclusive_files() {
    let (app, db) = app().await;
    let usenet = |host: &str| {
        json!({"name": "U", "kind": "usenet", "host": host, "port": 563,
               "use_tls": true, "username": "u", "secret": "p"})
    };
    let (status, created) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-clients",
        Some(usenet("news.example")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let uri = format!(
        "/api/v1/admin/download-clients/{}",
        created["id"].as_str().unwrap()
    );
    // Health rows need live files; foreign keys are not the point here.
    db.db()
        .query("INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('l', 'F', 'movies', '/m', 1)")
        .execute(db.db())
        .await
        .unwrap();
    let far = Timestamp::now().0 + 86_400_000;
    for (id, state) in [("f1", "suspect"), ("f2", "inconclusive"), ("f3", "healthy")] {
        db.db()
            .query(
                "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) \
                 VALUES (?, 'movie', 'm', 'l', ?, 1, 1, 'v1', 1)",
            )
            .bind(id)
            .bind(format!("{id}.kownip-stream"))
            .execute(db.db())
            .await
            .unwrap();
        db.db()
            .query(
                "INSERT INTO usenet_health (file_id, next_check_at, state, misses, updated_at) \
                 VALUES (?, ?, ?, 1, 1)",
            )
            .bind(id)
            .bind(far)
            .bind(state)
            .execute(db.db())
            .await
            .unwrap();
    }
    let rows = |db: &dbtest::TestDb| {
        let db = db.db().clone();
        async move {
            let mut out = Vec::new();
            for r in db
                .query("SELECT file_id, state, next_check_at FROM usenet_health ORDER BY file_id")
                .fetch_all(&db)
                .await
                .unwrap()
            {
                out.push((
                    r.get::<String>("file_id").unwrap(),
                    r.get::<String>("state").unwrap(),
                    r.get::<i64>("next_check_at").unwrap() < far,
                ));
            }
            out
        }
    };

    // Same provider (a name change only): nothing moves.
    let mut body = usenet("news.example");
    body["name"] = json!("U renamed");
    let (status, answer) = call(&app, Method::PUT, &uri, Some(body), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(rows(&db).await.iter().all(|r| !r.2));

    // A new host: suspect and inconclusive are due now and start over.
    let (status, answer) = call(
        &app,
        Method::PUT,
        &uri,
        Some(usenet("other.example")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        rows(&db).await,
        [
            ("f1".to_string(), "unknown".to_string(), true),
            ("f2".to_string(), "unknown".to_string(), true),
            ("f3".to_string(), "healthy".to_string(), false),
        ]
    );
}

#[tokio::test]
async fn a_found_release_lists_its_languages_and_custom_formats() {
    let fake = FakeHttp::start(|seen: &Seen| match seen.q("t") {
        "caps" => ok(CAPS),
        _ => ok(r#"<rss><channel>
            <item><title>The.Movie.2021.FRENCH.1080p.WEB-DL.H.264-GRP</title><guid>g1</guid>
              <link>https://feed.example/get/1</link>
              <enclosure url="https://feed.example/get/1" length="4294967296"/></item>
            </channel></rss>"#),
    })
    .await;
    let (app, db) = app().await;
    let quality = crate::acquisition::quality::Store::new(db.db().clone());
    let format = |name: &str, pattern: &str| -> moss_release::CustomFormat {
        serde_json::from_value(json!({
            "name": name,
            "conditions": [{"type": "title", "pattern": pattern}],
        }))
        .unwrap()
    };
    for (id, name, pattern) in [
        ("f1", "Web", "web-dl"),
        ("f2", "French", "french"),
        ("f3", "Remux", "remux"),
    ] {
        quality
            .create_format(id, &format(name, pattern), Timestamp::now())
            .await
            .unwrap();
    }
    let profile: moss_release::Profile = serde_json::from_value(json!({
        "name": "HD",
        "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
        "cutoff": 0,
        "upgrade_allowed": false,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
        "scores": [{"format": "f1", "score": 25}, {"format": "f3", "score": 100}],
    }))
    .unwrap();
    quality
        .create_profile("p1", &profile, Timestamp::now())
        .await
        .unwrap();
    call(
        &app,
        Method::POST,
        "/api/v1/admin/indexers",
        Some(indexer("Feed", &fake.url())),
        ADMIN,
    )
    .await;
    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/release-searches",
        Some(json!({"kind": "movie", "title": "The Movie", "year": 2021, "profile_id": "p1"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let release = &body["releases"][0];
    assert_eq!(release["languages"], json!(["French"]), "{release}");
    let mut formats = release["custom_formats"].as_array().unwrap().clone();
    formats.sort_by_key(|f| f["name"].as_str().unwrap().to_string());
    assert_eq!(
        formats,
        vec![
            json!({"name": "French", "score": 0}),
            json!({"name": "Web", "score": 25}),
        ]
    );
    assert_eq!(release["score"], 25);
}

#[tokio::test]
async fn indexer_and_client_tags_round_trip() {
    let (app, _db) = app().await;
    for (collection, mut body, code_want) in [
        (
            "/api/v1/admin/indexers",
            indexer("Tagged", "https://indexer.example"),
            "invalid_indexer",
        ),
        (
            "/api/v1/admin/download-clients",
            sab("Tagged", 8080),
            "invalid_download_client",
        ),
    ] {
        // No tags: an empty list.
        let (status, created) =
            call(&app, Method::POST, collection, Some(body.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["tags"], json!([]), "{collection}");
        let id = created["id"].as_str().unwrap().to_string();
        let uri = format!("{collection}/{id}");

        // Normalized on write, returned on read.
        body["tags"] = json!([" Anime", "4K", "anime"]);
        let (status, changed) = call(&app, Method::PUT, &uri, Some(body.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert_eq!(changed["tags"], json!(["4k", "anime"]), "{collection}");
        let (_, read) = call(&app, Method::GET, &uri, None, ADMIN).await;
        assert_eq!(read["tags"], json!(["4k", "anime"]), "{collection}");
        let (_, list) = call(&app, Method::GET, collection, None, ADMIN).await;
        assert_eq!(
            list["items"][0]["tags"],
            json!(["4k", "anime"]),
            "{collection}"
        );

        // A bad tag is refused on create and update, and nothing changes.
        for bad in [json!(["a b"]), json!([""]), json!(["x".repeat(41)])] {
            body["tags"] = bad.clone();
            for (method, path) in [
                (Method::POST, collection.to_string()),
                (Method::PUT, uri.clone()),
            ] {
                let (status, refused) =
                    call(&app, method.clone(), &path, Some(body.clone()), ADMIN).await;
                assert_eq!(
                    status,
                    StatusCode::BAD_REQUEST,
                    "{method} {path} {bad}: {refused}"
                );
                assert_eq!(code(&refused), code_want);
                assert_eq!(refused["error"]["details"]["field"], "tags");
            }
        }
        let (_, read) = call(&app, Method::GET, &uri, None, ADMIN).await;
        assert_eq!(read["tags"], json!(["4k", "anime"]), "{collection}");
    }
}

/// A built-in engine client body for the test endpoint; `kind` is `usenet`
/// or `torrent`.
fn builtin(kind: &str, port: u16, category: &str, on_demand: bool) -> Value {
    json!({
        "name": "Engine",
        "kind": kind,
        "host": "127.0.0.1",
        "port": port,
        "category": category,
        "on_demand": on_demand,
    })
}

/// Sets the Usenet engine's folder; the first call in the process wins.
fn usenet_folder() {
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    crate::download::engine_usenet::configure(folder.path().to_path_buf());
}

#[tokio::test]
async fn a_builtin_usenet_test_creates_the_folder_it_reports() {
    usenet_folder();
    let nntp = infinidysk_testkit::LoopbackServer::start(Vec::new())
        .await
        .unwrap();
    let (app, _db) = app().await;
    let (status, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-client-tests",
        Some(builtin(
            "usenet",
            nntp.addr().port(),
            "fresh-test-folder",
            false,
        )),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["ok"], true, "{result}");
    let dirs = result["output_dirs"].as_array().unwrap();
    assert_eq!(dirs.len(), 1, "{result}");
    assert_eq!(dirs[0]["readable"], true, "{result}");
    assert!(
        std::path::Path::new(dirs[0]["local"].as_str().unwrap()).is_dir(),
        "{result}"
    );
}

#[tokio::test]
async fn an_on_demand_builtin_usenet_test_reports_no_folder() {
    usenet_folder();
    let nntp = infinidysk_testkit::LoopbackServer::start(Vec::new())
        .await
        .unwrap();
    let (app, _db) = app().await;
    let (status, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-client-tests",
        Some(builtin(
            "usenet",
            nntp.addr().port(),
            "on-demand-test",
            true,
        )),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["output_dirs"], json!([]), "{result}");
}

/// Configures the torrent engine (once per process) with no DHT, trackers
/// or persistence, so it starts without a network.
fn torrent_engine() {
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    crate::download::engine_torrent::configure(crate::download::engine_torrent::EngineOptions {
        folder: folder.path().to_path_buf(),
        ..Default::default()
    });
}

#[tokio::test]
async fn a_builtin_torrent_test_creates_the_folder_it_reports() {
    torrent_engine();
    let (app, _db) = app().await;
    let (status, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-client-tests",
        Some(builtin("torrent", 1, "fresh-torrent-folder", false)),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["ok"], true, "{result}");
    let dirs = result["output_dirs"].as_array().unwrap();
    assert_eq!(dirs.len(), 1, "{result}");
    assert_eq!(dirs[0]["readable"], true, "{result}");
    assert!(
        std::path::Path::new(dirs[0]["local"].as_str().unwrap()).is_dir(),
        "{result}"
    );
}

#[tokio::test]
async fn an_on_demand_builtin_torrent_test_reports_no_folder() {
    torrent_engine();
    let (app, _db) = app().await;
    let (status, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/download-client-tests",
        Some(builtin("torrent", 1, "on-demand-torrent", true)),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["output_dirs"], json!([]), "{result}");
}

#[tokio::test]
async fn saving_or_testing_an_indexer_decides_whether_its_base_is_local() {
    let fake = FakeHttp::start(indexer_responder).await;
    let (app, db) = app().await;
    let store = Store::new(db.db().clone());

    // Saved on a loopback address: a local base.
    let id = fake_indexer(&app, &fake).await;
    assert_eq!(store.get_indexer(&id).await.unwrap().base_local, Some(true));

    // Moved to a name that does not resolve: undecided (treated as public).
    let uri = format!("/api/v1/admin/indexers/{id}");
    let mut moved = indexer("Fake", "https://nowhere.invalid");
    moved.as_object_mut().unwrap().remove("api_key");
    let (status, _) = call(&app, Method::PUT, &uri, Some(moved), ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(store.get_indexer(&id).await.unwrap().base_local, None);

    // A test of the saved indexer decides it again and stores it.
    store.set_base_local(&id, Some(false)).await.unwrap();
    let mut back = indexer("Fake", &fake.url());
    back.as_object_mut().unwrap().remove("api_key");
    let (_, _) = call(&app, Method::PUT, &uri, Some(back.clone()), ADMIN).await;
    store.set_base_local(&id, Some(false)).await.unwrap();
    back["id"] = json!(id);
    let (_, result) = call(
        &app,
        Method::POST,
        "/api/v1/admin/indexer-tests",
        Some(back),
        ADMIN,
    )
    .await;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(store.get_indexer(&id).await.unwrap().base_local, Some(true));
}

#[tokio::test]
async fn indexers_from_an_older_moss_are_decided_once_at_start() {
    let (_app, db) = app().await;
    let store = Store::new(db.db().clone());
    let input: IndexerInput =
        serde_json::from_value(indexer("Old", "http://127.0.0.1:9696")).unwrap();
    let (mut settings, _) = input.check().unwrap();
    store
        .create_indexer("i1", &settings, &Default::default(), None, Timestamp::now())
        .await
        .unwrap();
    settings.name = "Gone".into();
    settings.base_url = "https://nowhere.invalid".into();
    store
        .create_indexer("i2", &settings, &Default::default(), None, Timestamp::now())
        .await
        .unwrap();
    store
        .settle_base_local(&crate::indexer::Outbound::new())
        .await
        .unwrap();
    assert_eq!(
        store.get_indexer("i1").await.unwrap().base_local,
        Some(true)
    );
    // Still undecided: tried again at the next start.
    assert_eq!(store.get_indexer("i2").await.unwrap().base_local, None);
}

#[tokio::test]
async fn a_secret_that_does_not_open_shows_as_needing_input() {
    let fake = FakeHttp::start(indexer_responder).await;
    let (app, db) = app().await;
    let id = fake_indexer(&app, &fake).await;
    let uri = format!("/api/v1/admin/indexers/{id}");
    let (_, got) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(got["secret_problem"], Value::Null);

    db.db()
        .query("UPDATE indexers SET secret = ? WHERE id = ?")
        .bind("sealed:v1:AAAA")
        .bind(id.as_str())
        .execute(db.db())
        .await
        .unwrap();
    let (status, got) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["secret_problem"], "secret_unreadable");
    assert_eq!(got["api_key_set"], false);
    let (status, list) = call(&app, Method::GET, "/api/v1/admin/indexers", None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "the list still reads: {list}");

    // Entering the key again clears it.
    let (_, got) = call(
        &app,
        Method::PUT,
        &uri,
        Some(indexer("Fake", &fake.url())),
        ADMIN,
    )
    .await;
    assert_eq!(got["secret_problem"], Value::Null);
    assert_eq!(got["api_key_set"], true);
}
