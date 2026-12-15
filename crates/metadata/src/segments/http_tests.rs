//! The admin segment routes: the file view, edits and locks, the series list,
//! scope and "detect now".

use std::sync::Arc;

use serde_json::{json, Value};

use super::http::Handler;
use super::store;
use super::tests::{seed, DUR};
use moss_platform::api;
use moss_platform::db::dbtest::open_test_db;

struct Reply {
    status: u16,
    body: Value,
}

async fn call(
    router: &axum::Router,
    method: &str,
    target: &str,
    admin: bool,
    body: Option<Value>,
) -> Reply {
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(target)
        .header("X-User", "root");
    if admin {
        builder = builder.header("X-Admin", "1");
    }
    if body.is_some() {
        builder = builder.header(::http::header::CONTENT_TYPE, "application/json");
    }
    let request = builder
        .body(axum::body::Body::from(
            body.map(|b| b.to_string()).unwrap_or_default(),
        ))
        .expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status().as_u16();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    Reply {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or_default(),
    }
}

fn kinds(body: &Value, kind: &str) -> Vec<Value> {
    body["segments"]
        .as_array()
        .expect("segments")
        .iter()
        .filter(|s| s["kind"] == kind)
        .cloned()
        .collect()
}

#[tokio::test]
async fn admin_routes_edit_lock_and_scope() {
    let db = open_test_db().await;
    let info = json!({ "extra": { "chapters": [
        { "start_ms": 0, "end_ms": 60_000, "title": "Intro" },
        { "start_ms": 60_000, "title": "Part A" }
    ]}})
    .to_string();
    seed(&db, &info).await;
    store::import_chapters(&db).await.unwrap();
    store::resolve_file(&db, "f1").await.unwrap();

    let mut mux = api::Mux::new();
    Arc::new(Handler::new(db.db().clone(), None)).routes(&mut mux);
    let router = moss_catalog::testing::with_users(mux.router());
    let r = &router;

    // Admins only.
    let reply = call(r, "GET", "/api/v1/admin/segments/files/f1", false, None).await;
    assert_eq!(reply.status, 403);

    let reply = call(r, "GET", "/api/v1/admin/segments/files/f1", true, None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.body["duration_ms"], DUR);
    assert_eq!(kinds(&reply.body, "intro")[0]["source"], "chapter");
    let candidates = reply.body["candidates"].as_array().unwrap();
    assert!(candidates
        .iter()
        .any(|c| c["source"] == "chapter" && c["stale"] == false));
    assert_eq!(reply.body["locked_kinds"], json!([]));

    // Bad input.
    let reply = call(r, "GET", "/api/v1/admin/segments/files/nope", true, None).await;
    assert_eq!(reply.status, 404);
    let overlap = json!({ "spans": [
        { "start_ms": 0, "end_ms": 10_000 },
        { "start_ms": 5_000, "end_ms": 20_000 }
    ]});
    let reply = call(
        r,
        "PUT",
        "/api/v1/admin/segments/files/f1/intro",
        true,
        Some(overlap),
    )
    .await;
    assert_eq!(reply.status, 400, "{}", reply.body);
    let one = json!({ "spans": [{ "start_ms": 2_000, "end_ms": 50_000 }] });
    let reply = call(
        r,
        "PUT",
        "/api/v1/admin/segments/files/f1/nonsense",
        true,
        Some(one.clone()),
    )
    .await;
    assert_eq!(reply.status, 400);

    // Set by hand: manual and locked.
    let reply = call(
        r,
        "PUT",
        "/api/v1/admin/segments/files/f1/intro",
        true,
        Some(one),
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let intro = &kinds(&reply.body, "intro")[0];
    assert_eq!(
        (intro["start_ms"].as_i64(), intro["source"].as_str()),
        (Some(2_000), Some("manual"))
    );
    assert_eq!(intro["locked"], true);
    assert_eq!(reply.body["locked_kinds"], json!(["intro"]));

    // Re-resolve keeps it; unlock gives the chapter back.
    let reply = call(
        r,
        "POST",
        "/api/v1/admin/segments/files/f1/resolve",
        true,
        None,
    )
    .await;
    assert_eq!(kinds(&reply.body, "intro")[0]["start_ms"], 2_000);
    let reply = call(
        r,
        "DELETE",
        "/api/v1/admin/segments/files/f1/intro",
        true,
        None,
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(kinds(&reply.body, "intro")[0]["source"], "chapter");
    assert_eq!(reply.body["locked_kinds"], json!([]));

    // Lock as is.
    let reply = call(
        r,
        "POST",
        "/api/v1/admin/segments/files/f1/intro/lock",
        true,
        None,
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(kinds(&reply.body, "intro")[0]["locked"], true);

    // The series list.
    let reply = call(r, "GET", "/api/v1/admin/segments/series/ser", true, None).await;
    assert_eq!(reply.status, 200);
    let episodes = reply.body["episodes"].as_array().unwrap();
    assert_eq!(episodes.len(), 1);
    assert_eq!(episodes[0]["file_id"], "f1");
    assert_eq!(episodes[0]["locked_kinds"], json!(["intro"]));

    // Scope.
    let reply = call(
        r,
        "PUT",
        "/api/v1/admin/segments/scope/libraries/lib",
        true,
        Some(json!({ "mode": "new", "budget_bytes": 1_000_000_000 })),
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.body["mode"], "new");
    assert!(reply.body["since"].is_i64());
    let bad = json!({ "mode": "sometimes" });
    let reply = call(
        r,
        "PUT",
        "/api/v1/admin/segments/scope/libraries/lib",
        true,
        Some(bad),
    )
    .await;
    assert_eq!(reply.status, 400);
    let reply = call(
        r,
        "PUT",
        "/api/v1/admin/segments/scope/libraries/nope",
        true,
        Some(json!({ "mode": "off" })),
    )
    .await;
    assert_eq!(reply.status, 404);
    let reply = call(
        r,
        "PUT",
        "/api/v1/admin/segments/scope/series/ser",
        true,
        Some(json!({ "include": false })),
    )
    .await;
    assert_eq!(reply.status, 200);
    let reply = call(r, "GET", "/api/v1/admin/segments/scope", true, None).await;
    assert_eq!(reply.body["libraries"][0]["library_id"], "lib");
    assert_eq!(reply.body["libraries"][0]["kind"], "shows");
    assert_eq!(reply.body["libraries"][0]["mode"], "new");
    assert_eq!(reply.body["libraries"][0]["budget_bytes"], 1_000_000_000);
    assert_eq!(reply.body["libraries"][0]["read_today_bytes"], 0);
    assert_eq!(
        reply.body["series"],
        json!([{ "series_id": "ser", "include": false }])
    );
    call(
        r,
        "PUT",
        "/api/v1/admin/segments/scope/series/ser",
        true,
        Some(json!({ "include": null })),
    )
    .await;
    let reply = call(r, "GET", "/api/v1/admin/segments/scope", true, None).await;
    assert_eq!(reply.body["series"], json!([]));

    // An unknown series has no list and cannot be put in scope; an entry that
    // outlived its series can be cleared.
    let gone = "/api/v1/admin/segments/series/gone";
    assert_eq!(call(r, "GET", gone, true, None).await.status, 404);
    for (include, status) in [(json!(true), 404), (Value::Null, 200)] {
        let reply = call(
            r,
            "PUT",
            "/api/v1/admin/segments/scope/series/gone",
            true,
            Some(json!({ "include": include })),
        )
        .await;
        assert_eq!(reply.status, status, "{}", reply.body);
    }

    // Detection off: detect now is refused.
    let reply = call(
        r,
        "POST",
        "/api/v1/admin/segments/detect",
        true,
        Some(json!({ "kind": "series", "id": "ser" })),
    )
    .await;
    assert_eq!(reply.status, 409);

    // So is reading the pictures, after the window is checked.
    for (query, status, code) in [
        ("", 400, "invalid_segments"),
        ("?start_ms=0&len_ms=1000", 400, "invalid_segments"),
        ("?start_ms=0&len_ms=1000&count=0", 400, "invalid_segments"),
        ("?start_ms=0&len_ms=1000&count=101", 400, "invalid_segments"),
        ("?start_ms=-1&len_ms=1000&count=5", 400, "invalid_segments"),
        ("?start_ms=0&len_ms=99&count=5", 400, "invalid_segments"),
        (
            "?start_ms=0&len_ms=1200001&count=5",
            400,
            "invalid_segments",
        ),
        (
            "?start_ms=99999999999&len_ms=1000&count=5",
            400,
            "invalid_segments",
        ),
        ("?start_ms=0&len_ms=1000&count=5", 409, "detection_off"),
    ] {
        let target = format!("/api/v1/admin/segments/files/f1/frames{query}");
        let reply = call(r, "GET", &target, true, None).await;
        assert_eq!(reply.status, status, "{query}: {}", reply.body);
        assert_eq!(reply.body["error"]["code"], code, "{query}");
    }
}
