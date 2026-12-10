use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::*;
use crate::acquisition::quality::Store;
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

#[tokio::test]
async fn a_profile_keeps_its_size_limits_and_a_bad_one_names_its_quality() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let url = "/api/v1/admin/quality-profiles";
    let post = |body: Value| call(&app, Method::POST, url, Some(body), ADMIN);

    // A profile with no sizes lists an empty set.
    let (status, plain) = post(profile("Plain")).await;
    assert_eq!(status, StatusCode::CREATED, "{plain}");
    assert_eq!(plain["sizes"], json!([]));

    let mut sized = profile("Sized");
    sized["sizes"] = json!([
        {"quality": "sdtv", "min": 1.0, "preferred": 5.0, "max": 20.0},
        {"quality": "webrip-1080p", "min": 10.0, "preferred": null, "max": null},
    ]);
    let (status, created) = post(sized.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["sizes"], sized["sizes"]);
    let id = created["id"].as_str().unwrap();
    let uri = format!("{url}/{id}");
    let (_, read) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(read["sizes"], sized["sizes"]);

    // A change replaces the set, and an empty set clears it.
    sized["sizes"] = json!([{"quality": "sdtv", "min": 2.0, "preferred": null, "max": 9.0}]);
    let (status, put) = call(&app, Method::PUT, &uri, Some(sized.clone()), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["sizes"], sized["sizes"]);
    sized["sizes"] = json!([]);
    let (_, put) = call(&app, Method::PUT, &uri, Some(sized), ADMIN).await;
    assert_eq!(put["sizes"], json!([]));

    // Each refusal names its reason and the quality.
    let refused = |sizes: Value, reason: &'static str, quality: &'static str| {
        let mut body = profile("Bad");
        body["sizes"] = sizes;
        let app = &app;
        async move {
            let (status, err) = call(app, Method::POST, url, Some(body), ADMIN).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
            assert_eq!(err["error"]["code"], "invalid_profile");
            assert_eq!(err["error"]["details"]["reason"], reason);
            assert_eq!(err["error"]["details"]["quality"], quality);
        }
    };
    refused(
        json!([{"quality": "bluray-1080p", "min": 1, "preferred": null, "max": null}]),
        "size_not_in_profile",
        "bluray-1080p",
    )
    .await;
    refused(
        json!([
            {"quality": "sdtv", "min": 1, "preferred": null, "max": null},
            {"quality": "sdtv", "min": 2, "preferred": null, "max": null},
        ]),
        "duplicate_size",
        "sdtv",
    )
    .await;
    refused(
        json!([{"quality": "webdl-720p", "min": 30, "preferred": null, "max": 20}]),
        "invalid_size",
        "webdl-720p",
    )
    .await;

    // A group name is not a quality: the body does not decode.
    let mut group = profile("Bad");
    group["sizes"] = json!([{"quality": "WEB 1080p", "min": 1, "preferred": null, "max": null}]);
    let (status, err) = post(group).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "invalid_json");
}

#[tokio::test]
async fn a_title_is_set_trimmed_listed_and_cleared() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let uri = "/api/v1/admin/qualities/webdl-1080p/title";
    let find = |list: &Value| {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["key"] == "webdl-1080p")
            .unwrap()
            .clone()
    };
    let (_, list) = call(&app, Method::GET, "/api/v1/admin/qualities", None, ADMIN).await;
    assert_eq!(find(&list)["title"], "WEBDL-1080p");

    let (status, body) = call(
        &app,
        Method::PUT,
        uri,
        Some(json!({"title": "  Web 1080  "})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["title"], "Web 1080");
    assert_eq!(body["name"], "WEBDL-1080p");
    let (_, list) = call(&app, Method::GET, "/api/v1/admin/qualities", None, ADMIN).await;
    assert_eq!(find(&list)["title"], "Web 1080");

    // The limits are not touched by a title.
    assert_eq!(find(&list)["customized"], false);

    // The quality's own name, or nothing, clears the title.
    for clear in ["", "WEBDL-1080p"] {
        call(
            &app,
            Method::PUT,
            uri,
            Some(json!({"title": "Web 1080"})),
            ADMIN,
        )
        .await;
        let (status, body) =
            call(&app, Method::PUT, uri, Some(json!({"title": clear})), ADMIN).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["title"], "WEBDL-1080p");
    }
    // Resetting the limits keeps the title.
    call(
        &app,
        Method::PUT,
        uri,
        Some(json!({"title": "Web 1080"})),
        ADMIN,
    )
    .await;
    call(
        &app,
        Method::DELETE,
        "/api/v1/admin/qualities/webdl-1080p",
        None,
        ADMIN,
    )
    .await;
    let (_, list) = call(&app, Method::GET, "/api/v1/admin/qualities", None, ADMIN).await;
    assert_eq!(find(&list)["title"], "Web 1080");
}

#[tokio::test]
async fn bad_titles_and_unknown_qualities_are_refused() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let uri = "/api/v1/admin/qualities/webdl-1080p/title";
    let (status, body) = call(
        &app,
        Method::PUT,
        uri,
        Some(json!({"title": "t".repeat(101)})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_title");
    let (status, _) = call(&app, Method::PUT, uri, Some(json!({"name": "x"})), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        &app,
        Method::PUT,
        "/api/v1/admin/qualities/nope/title",
        Some(json!({"title": "x"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&app, Method::PUT, uri, Some(json!({"title": "x"})), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

// --- custom formats ---------------------------------------------------------------

const FORMATS: &str = "/api/v1/admin/custom-formats";

fn format(name: &str) -> Value {
    json!({
        "name": name,
        "conditions": [
            {"type": "modifier", "value": "remux", "required": true},
            {"type": "title", "pattern": "dts", "negate": false},
        ],
    })
}

async fn make_format(app: &axum::Router, name: &str) -> String {
    let (status, body) = call(app, Method::POST, FORMATS, Some(format(name)), ADMIN).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn the_format_routes_need_an_administrator() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    for (method, uri) in [
        (Method::GET, FORMATS),
        (Method::POST, FORMATS),
        (Method::PUT, "/api/v1/admin/custom-formats/x"),
        (Method::DELETE, "/api/v1/admin/custom-formats/x"),
        (Method::POST, "/api/v1/admin/custom-format-tests"),
    ] {
        let (status, _) = call(&app, method.clone(), uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        let (status, _) = call(&app, method.clone(), uri, None, Some(false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
    }
}

#[tokio::test]
async fn a_format_is_created_read_changed_listed_and_deleted() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let id = make_format(&app, "Remux DTS").await;
    let uri = format!("{FORMATS}/{id}");

    let (status, read) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read["name"], "Remux DTS");
    assert_eq!(read["conditions"][0]["required"], true);
    assert_eq!(read["conditions"][1]["pattern"], "dts");
    assert!(read["created_at"].is_string());

    let mut changed = format("Remux or DTS");
    changed["conditions"].as_array_mut().unwrap().pop();
    let (status, put) = call(&app, Method::PUT, &uri, Some(changed), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["name"], "Remux or DTS");
    assert_eq!(put["conditions"].as_array().unwrap().len(), 1);

    make_format(&app, "alpha").await;
    let (_, list) = call(&app, Method::GET, FORMATS, None, ADMIN).await;
    let names: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["alpha", "Remux or DTS"]);

    let (status, _) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    for method in [Method::GET, Method::DELETE] {
        let (status, _) = call(&app, method, &uri, None, ADMIN).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let (status, _) = call(&app, Method::PUT, &uri, Some(format("x")), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_format_name_is_unique_ignoring_case() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let a = make_format(&app, "HDR").await;
    let (status, body) = call(&app, Method::POST, FORMATS, Some(format(" hdr ")), ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "format_name_taken");
    assert_eq!(body["error"]["details"]["field"], "name");
    let b = make_format(&app, "Atmos").await;
    let (status, _) = call(
        &app,
        Method::PUT,
        &format!("{FORMATS}/{b}"),
        Some(format("hdr")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // A format may keep its own name.
    let (status, _) = call(
        &app,
        Method::PUT,
        &format!("{FORMATS}/{a}"),
        Some(format("HDR")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn an_invalid_format_names_its_reason_and_condition() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let cases = [
        (
            json!({"name": "x", "conditions": []}),
            "no_conditions",
            Value::Null,
        ),
        (
            json!({"name": " ", "conditions": [{"type": "resolution", "value": 720}]}),
            "empty_name",
            Value::Null,
        ),
        (
            json!({"name": "x", "conditions": [
                {"type": "resolution", "value": 720},
                {"type": "title", "pattern": "(oops"},
            ]}),
            "bad_pattern",
            json!(1),
        ),
        (
            json!({"name": "x", "conditions": [{"type": "source", "value": "vhs"}]}),
            "unknown_key",
            json!(0),
        ),
        (
            json!({"name": "x", "conditions": [{"type": "size", "min_gb": 5, "max_gb": 1}]}),
            "bad_range",
            json!(0),
        ),
    ];
    for (body, reason, condition) in cases {
        let (status, got) = call(&app, Method::POST, FORMATS, Some(body.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(got["error"]["code"], "invalid_format");
        assert_eq!(got["error"]["details"]["reason"], reason, "{body}");
        assert_eq!(got["error"]["details"]["condition"], condition, "{body}");
    }
    // A condition type that does not exist, and a field that does not belong.
    for body in [
        json!({"name": "x", "conditions": [{"type": "colour", "value": "red"}]}),
        json!({"name": "x", "conditions": [{"type": "resolution", "value": 720, "x": 1}]}),
        json!({"name": "x", "conditions": [{"type": "resolution", "value": 720}], "y": 1}),
    ] {
        let (status, got) = call(&app, Method::POST, FORMATS, Some(body.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(got["error"]["code"], "invalid_json", "{body}");
    }
    let (_, list) = call(&app, Method::GET, FORMATS, None, ADMIN).await;
    assert!(list["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_condition_name_is_kept_and_a_long_one_is_refused() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let body = json!({"name": "x", "conditions": [
        {"type": "resolution", "value": 720},
        {"type": "modifier", "value": "remux", "name": "Is a remux"},
    ]});
    let (status, created) = call(&app, Method::POST, FORMATS, Some(body), ADMIN).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap();
    let (_, got) = call(&app, Method::GET, &format!("{FORMATS}/{id}"), None, ADMIN).await;
    assert!(got["conditions"][0].get("name").is_none());
    assert_eq!(got["conditions"][1]["name"], "Is a remux");

    let long = "n".repeat(101);
    let body = json!({"name": "y", "conditions": [
        {"type": "resolution", "value": 720},
        {"type": "resolution", "value": 1080, "name": long},
    ]});
    let (status, got) = call(&app, Method::POST, FORMATS, Some(body), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(got["error"]["code"], "invalid_format");
    assert_eq!(got["error"]["details"]["reason"], "name_too_long");
    assert_eq!(got["error"]["details"]["condition"], 1);
}

fn scored_profile(name: &str, scores: Value) -> Value {
    let mut p = profile(name);
    p["scores"] = scores;
    p
}

#[tokio::test]
async fn a_profile_keeps_its_format_scores_and_refuses_unknown_formats() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let format_id = make_format(&app, "HDR").await;
    let profiles = "/api/v1/admin/quality-profiles";

    let (status, created) = call(
        &app,
        Method::POST,
        profiles,
        Some(scored_profile(
            "HD",
            json!([{"format": format_id, "score": -40}]),
        )),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        created["scores"],
        json!([{"format": format_id, "score": -40}])
    );
    let uri = format!("{profiles}/{}", created["id"].as_str().unwrap());
    let (_, read) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(read["scores"][0]["score"], -40);

    // A profile written without scores shows an empty list.
    let (_, plain) = call(&app, Method::POST, profiles, Some(profile("SD")), ADMIN).await;
    assert_eq!(plain["scores"], json!([]));

    let unknown = scored_profile("X", json!([{"format": "nope", "score": 1}]));
    for (method, uri) in [
        (Method::POST, profiles.to_string()),
        (Method::PUT, uri.clone()),
    ] {
        let (status, body) = call(&app, method, &uri, Some(unknown.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "unknown_format");
        assert_eq!(body["error"]["details"]["format"], "nope");
    }
    // The rule on one format with two scores is the profile's own.
    let twice = scored_profile(
        "Y",
        json!([{"format": format_id, "score": 1}, {"format": format_id, "score": 2}]),
    );
    let (status, body) = call(&app, Method::POST, profiles, Some(twice), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["details"]["reason"], "duplicate_score");
    let (_, read) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(
        read["scores"][0]["score"], -40,
        "a refused update changes nothing"
    );
}

#[tokio::test]
async fn deleting_a_format_removes_its_scores_from_every_profile() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let keep = make_format(&app, "Keep").await;
    let drop = make_format(&app, "Drop").await;
    let profiles = "/api/v1/admin/quality-profiles";
    let both = json!([{"format": keep, "score": 5}, {"format": drop, "score": 9}]);
    let (_, a) = call(
        &app,
        Method::POST,
        profiles,
        Some(scored_profile("A", both)),
        ADMIN,
    )
    .await;
    let only_keep = json!([{"format": keep, "score": 7}]);
    let (_, b) = call(
        &app,
        Method::POST,
        profiles,
        Some(scored_profile("B", only_keep)),
        ADMIN,
    )
    .await;

    let (status, _) = call(
        &app,
        Method::DELETE,
        &format!("{FORMATS}/{drop}"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, a) = call(
        &app,
        Method::GET,
        &format!("{profiles}/{}", a["id"].as_str().unwrap()),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(a["scores"], json!([{"format": keep, "score": 5}]));
    let (_, b) = call(
        &app,
        Method::GET,
        &format!("{profiles}/{}", b["id"].as_str().unwrap()),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(b["scores"], json!([{"format": keep, "score": 7}]));
}

#[tokio::test]
async fn the_test_route_parses_matches_and_scores_per_profile() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let remux = make_format(&app, "Remux").await;
    let (status, _) = call(
        &app,
        Method::POST,
        FORMATS,
        Some(
            json!({"name": "Free", "conditions": [{"type": "indexer_flag", "value": "freeleech"}]}),
        ),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    // Remux needs a REMUX modifier and a DTS word (the helper's two conditions
    // are different types, so both must hold).
    let profiles = "/api/v1/admin/quality-profiles";
    let (_, p) = call(
        &app,
        Method::POST,
        profiles,
        Some(scored_profile(
            "Strict",
            json!([{"format": remux, "score": 25}]),
        )),
        ADMIN,
    )
    .await;
    let mut floor = scored_profile("Floor", json!([{"format": remux, "score": 25}]));
    floor["formats"] = json!({"min": 10, "cutoff": 0, "min_upgrade": 1});
    call(&app, Method::POST, profiles, Some(floor), ADMIN).await;

    let test = "/api/v1/admin/custom-format-tests";
    let (status, body) = call(
        &app,
        Method::POST,
        test,
        Some(json!({"name": "The.Movie.2020.1080p.BluRay.REMUX.AVC.DTS-HD.MA-GRP"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["parsed"]["title"], "The Movie");
    assert_eq!(body["parsed"]["year"], 2020);
    assert_eq!(body["parsed"]["quality"], "remux-1080p");
    assert_eq!(body["parsed"]["group"], "GRP");
    assert_eq!(body["parsed"]["modifier"], "remux");
    assert_eq!(body["matches"], json!([{"id": remux, "name": "Remux"}]));
    assert!(body["draft_matches"].is_null());
    let by_name = |n: &str| {
        body["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["profile_name"] == n)
            .unwrap()
            .clone()
    };
    assert_eq!(by_name("Strict")["score"], 25);
    assert_eq!(by_name("Strict")["allowed"], true);
    assert_eq!(by_name("Strict")["profile_id"], p["id"]);

    // A name that matches nothing scores 0; the profile with a minimum of 10
    // refuses it.
    let (_, none) = call(
        &app,
        Method::POST,
        test,
        Some(json!({"name": "The.Movie.2020.1080p.WEB-DL.x264-GRP", "size_bytes": 1000})),
        ADMIN,
    )
    .await;
    assert_eq!(none["matches"], json!([]));
    let floor = none["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["profile_name"] == "Floor")
        .unwrap();
    assert_eq!(
        (floor["score"].as_i64(), floor["allowed"].as_bool()),
        (Some(0), Some(false))
    );

    // Indexer flags reach the formats, and an unsaved format is tested too.
    let (_, flagged) = call(
        &app,
        Method::POST,
        test,
        Some(json!({
            "name": "The.Movie.2020.1080p.WEB-DL.x264-GRP",
            "flags": ["FreeLeech"],
            "format": {"name": "Draft", "conditions": [{"type": "source", "value": "web-dl"}]},
        })),
        ADMIN,
    )
    .await;
    assert_eq!(flagged["matches"][0]["name"], "Free");
    assert_eq!(flagged["draft_matches"], true);
    let (_, miss) = call(
        &app,
        Method::POST,
        test,
        Some(json!({
            "name": "The.Movie.2020.1080p.WEB-DL.x264-GRP",
            "format": {"name": "Draft", "conditions": [{"type": "source", "value": "bluray"}]},
        })),
        ADMIN,
    )
    .await;
    assert_eq!(miss["draft_matches"], false);
}

#[tokio::test]
async fn the_test_route_refuses_bad_input() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let test = "/api/v1/admin/custom-format-tests";
    for name in ["", "   ", &"a".repeat(1001)] {
        let (status, body) =
            call(&app, Method::POST, test, Some(json!({"name": name})), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "invalid_release_name");
    }
    let (status, body) = call(
        &app,
        Method::POST,
        test,
        Some(json!({"name": "x", "format": {"name": "d", "conditions": []}})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_format");
}
