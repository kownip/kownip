use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::store::Store;
use super::*;
use crate::platform::db::dbtest;
use crate::platform::identity::{with_user, User};

fn router(store: Store) -> axum::Router {
    let mut mux = api::Mux::new();
    Handler::new(store).routes(&mut mux);
    mux.router()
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

fn profile(name: &str) -> Value {
    json!({
        "name": name,
        "items": [
            {"qualities": ["sdtv"], "allowed": true},
            {"qualities": ["webdl-720p"], "allowed": true},
            {"name": "WEB 1080p", "qualities": ["webdl-1080p", "webrip-1080p"], "allowed": true},
        ],
        "cutoff": 2,
        "upgrade_allowed": true,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    })
}

const ADMIN: Option<bool> = Some(true);

#[tokio::test]
async fn the_routes_need_an_administrator() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    for (method, uri) in [
        (Method::GET, "/api/v1/admin/qualities"),
        (Method::GET, "/api/v1/admin/quality-profiles"),
        (Method::DELETE, "/api/v1/admin/quality-profiles/x"),
    ] {
        let (status, _) = call(&app, method.clone(), uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        let (status, _) = call(&app, method.clone(), uri, None, Some(false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
    }
}

#[tokio::test]
async fn the_list_has_every_quality_with_its_limits() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let (status, body) = call(&app, Method::GET, "/api/v1/admin/qualities", None, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 30);
    let web = items.iter().find(|i| i["key"] == "webdl-1080p").unwrap();
    assert_eq!(web["name"], "WEBDL-1080p");
    assert_eq!(web["customized"], false);
    assert_eq!(web["limits"], web["defaults"]);
    // A quality with no maximum shows null.
    let remux = items.iter().find(|i| i["key"] == "remux-1080p").unwrap();
    assert!(remux["limits"]["max"].is_null());
}

#[tokio::test]
async fn limits_are_set_shown_and_reset() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let uri = "/api/v1/admin/qualities/webdl-1080p";
    let (status, body) = call(
        &app,
        Method::PUT,
        uri,
        Some(json!({"min": 5.5, "preferred": 20.0, "max": null})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["customized"], true);
    assert_eq!(body["limits"]["min"], 5.5);
    assert!(body["limits"]["max"].is_null());

    // Saving again replaces the row.
    let (status, _) = call(
        &app,
        Method::PUT,
        uri,
        Some(json!({"min": 6.0, "preferred": null, "max": 90.0})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = call(&app, Method::GET, "/api/v1/admin/qualities", None, ADMIN).await;
    let web = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["key"] == "webdl-1080p")
        .unwrap();
    // The body writes a whole number without a fraction, so compare as numbers.
    assert_eq!(web["limits"]["min"].as_f64(), Some(6.0));
    assert!(web["limits"]["preferred"].is_null());
    assert_eq!(web["limits"]["max"].as_f64(), Some(90.0));
    assert_eq!(web["customized"], true);

    let (status, _) = call(&app, Method::DELETE, uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = call(&app, Method::GET, "/api/v1/admin/qualities", None, ADMIN).await;
    let web = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["key"] == "webdl-1080p")
        .unwrap();
    assert_eq!(web["customized"], false);
}

#[tokio::test]
async fn limits_equal_to_the_defaults_are_not_stored() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    let app = router(store.clone());
    let defaults = Quality::WebDl1080p.default_limits();
    let (status, body) = call(
        &app,
        Method::PUT,
        "/api/v1/admin/qualities/webdl-1080p",
        Some(serde_json::to_value(defaults).unwrap()),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["customized"], false);
    assert!(store.size_overrides().await.unwrap().is_empty());
}

#[tokio::test]
async fn bad_limits_and_unknown_qualities_are_refused() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let (status, body) = call(
        &app,
        Method::PUT,
        "/api/v1/admin/qualities/webdl-1080p",
        Some(json!({"min": 50.0, "preferred": null, "max": 10.0})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_size_limits");
    let (status, _) = call(
        &app,
        Method::PUT,
        "/api/v1/admin/qualities/webdl-1080p",
        Some(json!({"min": -1.0, "preferred": null, "max": null})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        &app,
        Method::PUT,
        "/api/v1/admin/qualities/nope",
        Some(json!({"min": 1.0, "preferred": null, "max": null})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        &app,
        Method::DELETE,
        "/api/v1/admin/qualities/nope",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_profile_is_created_read_changed_and_deleted() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let (status, created) = call(
        &app,
        Method::POST,
        "/api/v1/admin/quality-profiles",
        Some(profile("HD")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["name"], "HD");
    assert_eq!(created["items"][2]["name"], "WEB 1080p");
    assert!(created["created_at"].is_string());

    let uri = format!("/api/v1/admin/quality-profiles/{id}");
    let (status, read) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read["cutoff"], 2);

    let mut changed = profile("HD renamed");
    changed["upgrade_allowed"] = json!(false);
    let (status, put) = call(&app, Method::PUT, &uri, Some(changed), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["name"], "HD renamed");
    assert_eq!(put["upgrade_allowed"], false);

    let (_, list) = call(
        &app,
        Method::GET,
        "/api/v1/admin/quality-profiles",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    let (status, _) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&app, Method::PUT, &uri, Some(profile("x")), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn profiles_list_by_name() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    for name in ["Zed", "alpha", "Mid"] {
        let (status, _) = call(
            &app,
            Method::POST,
            "/api/v1/admin/quality-profiles",
            Some(profile(name)),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let (_, list) = call(
        &app,
        Method::GET,
        "/api/v1/admin/quality-profiles",
        None,
        ADMIN,
    )
    .await;
    let names: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["alpha", "Mid", "Zed"]);
}

#[tokio::test]
async fn a_name_is_unique_ignoring_case() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let (_, a) = call(
        &app,
        Method::POST,
        "/api/v1/admin/quality-profiles",
        Some(profile("HD")),
        ADMIN,
    )
    .await;
    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/quality-profiles",
        Some(profile(" hd ")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "profile_name_taken");
    // A second profile cannot take the first one's name by an update either,
    // but a profile may keep its own name.
    let (_, b) = call(
        &app,
        Method::POST,
        "/api/v1/admin/quality-profiles",
        Some(profile("SD")),
        ADMIN,
    )
    .await;
    let uri_b = format!(
        "/api/v1/admin/quality-profiles/{}",
        b["id"].as_str().unwrap()
    );
    let (status, _) = call(&app, Method::PUT, &uri_b, Some(profile("hd")), ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let uri_a = format!(
        "/api/v1/admin/quality-profiles/{}",
        a["id"].as_str().unwrap()
    );
    let (status, _) = call(&app, Method::PUT, &uri_a, Some(profile("HD")), ADMIN).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn an_invalid_profile_names_its_reason() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let mut bad = profile("HD");
    bad["cutoff"] = json!(9);
    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/quality-profiles",
        Some(bad),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_profile");
    assert_eq!(body["error"]["details"]["reason"], "cutoff_out_of_range");

    let mut unknown = profile("HD");
    unknown["items"][0]["qualities"] = json!(["not-a-quality"]);
    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/quality-profiles",
        Some(unknown),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_json");

    let mut extra = profile("HD");
    extra["colour"] = json!("red");
    let (status, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/quality-profiles",
        Some(extra),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
