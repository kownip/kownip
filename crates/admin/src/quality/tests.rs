use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::*;
use moss_acquisition::quality::Store;
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};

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

/// The server default profile is stored, not "the first by name": the first
/// profile made becomes it, and no rename moves it.
#[tokio::test]
async fn the_first_profile_is_the_default_and_a_rename_keeps_it() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    let app = router(store.clone());
    let url = "/api/v1/admin/quality-profiles";
    let (_, zeta) = call(&app, Method::POST, url, Some(profile("Zeta")), ADMIN).await;
    let (_, beta) = call(&app, Method::POST, url, Some(profile("Beta")), ADMIN).await;
    let zeta = zeta["id"].as_str().unwrap().to_string();
    let beta = beta["id"].as_str().unwrap().to_string();
    assert_eq!(store.default_profile().await.unwrap(), Some(zeta.clone()));

    // Renames that change the name order change nothing.
    for (id, name) in [(&zeta, "Alpha"), (&beta, "Aaa"), (&zeta, "zzz")] {
        let (status, body) = call(
            &app,
            Method::PUT,
            &format!("{url}/{id}"),
            Some(profile(name)),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(store.default_profile().await.unwrap(), Some(zeta.clone()));
    }
}

/// A profile that something uses is not deleted without a replacement; with
/// one, every reference moves to it in the same step.
#[tokio::test]
async fn a_profile_in_use_needs_a_replacement_to_be_deleted() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    let app = router(store.clone());
    let url = "/api/v1/admin/quality-profiles";
    let (_, old) = call(&app, Method::POST, url, Some(profile("Old")), ADMIN).await;
    let (_, new) = call(&app, Method::POST, url, Some(profile("New")), ADMIN).await;
    let old = old["id"].as_str().unwrap().to_string();
    let new = new["id"].as_str().unwrap().to_string();
    db.db()
        .query(
            "INSERT INTO requests (id, user_id, metadata_id, kind, library_id, profile_id, state, created_at, updated_at) \
             VALUES ('r1', 'u1', 'm1', 'movie', 'l1', ?, 'wanted', 1, 1)",
        )
        .bind(old.as_str())
        .execute(db.db())
        .await
        .unwrap();

    // In use: the server default and one request.
    let (status, usage) = call(
        &app,
        Method::GET,
        &format!("{url}/{old}/usage"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{usage}");
    assert_eq!(usage["server_default"], json!(true));
    assert_eq!(usage["requests"], json!(1));
    let (status, err) = call(&app, Method::DELETE, &format!("{url}/{old}"), None, ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["error"]["code"], json!("profile_in_use"));
    assert_eq!(err["error"]["details"]["requests"], json!(1));

    // A replacement that is the profile itself, or none, is refused.
    for bad in [old.as_str(), "nope"] {
        let (status, err) = call(
            &app,
            Method::DELETE,
            &format!("{url}/{old}?replacement={bad}"),
            None,
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
        assert_eq!(err["error"]["code"], json!("invalid_replacement"));
    }

    let (status, _) = call(
        &app,
        Method::DELETE,
        &format!("{url}/{old}?replacement={new}"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(store.default_profile().await.unwrap(), Some(new.clone()));
    let row = db
        .db()
        .query("SELECT profile_id FROM requests WHERE id = 'r1'")
        .fetch_one(db.db())
        .await
        .unwrap();
    assert_eq!(row.get::<String>("profile_id").unwrap(), new);

    // The last profile, used by nothing but the default, may go.
    db.db().execute("DELETE FROM requests").await.unwrap();
    let (status, err) = call(&app, Method::DELETE, &format!("{url}/{new}"), None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{err}");
    assert_eq!(store.default_profile().await.unwrap(), None);
}

/// A naming pattern names a format by its name, so a rename rewrites the
/// pattern in the same step, a name a pattern cannot hold is refused, and a
/// format a pattern names is not deleted.
#[tokio::test]
async fn a_format_rename_rewrites_the_naming_patterns_that_name_it() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let naming = moss_acquisition::naming::Store::new(db.db().clone());
    let id = make_format(&app, "HDR").await;
    let other = make_format(&app, "DV").await;
    let config = moss_release::naming::Config {
        movie_file: "{Movie Title} {Custom Format:hdr} {[Custom Formats:-HDR,DV]}".into(),
        ..Default::default()
    };
    naming
        .put(&config, moss_platform::timestamp::Timestamp::now())
        .await
        .unwrap();

    let uri = format!("{FORMATS}/{id}");
    let (status, put) = call(&app, Method::PUT, &uri, Some(format("HDR10")), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(
        naming.get().await.unwrap().movie_file,
        "{Movie Title} {Custom Format:HDR10} {[Custom Formats:-HDR10,DV]}"
    );

    // A name a pattern cannot hold is refused, and nothing changes.
    let (status, err) = call(&app, Method::PUT, &uri, Some(format("HDR/DV")), ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["error"]["code"], "format_in_naming");
    let (_, read) = call(&app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(read["name"], "HDR10");

    // A format a pattern names is not deleted; one no pattern names is.
    let (status, err) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["error"]["details"]["patterns"], json!(["movie_file"]));
    naming
        .put(
            &moss_release::naming::Config::default(),
            moss_platform::timestamp::Timestamp::now(),
        )
        .await
        .unwrap();
    let (status, _) = call(&app, Method::DELETE, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // A naming save that names a format that does not exist is refused.
    let unknown = moss_release::naming::Config {
        movie_file: "{Movie Title} {Custom Format:HDR10}".into(),
        ..Default::default()
    };
    assert!(matches!(
        naming
            .put(&unknown, moss_platform::timestamp::Timestamp::now())
            .await,
        Err(moss_acquisition::naming::Error::UnknownFormats(_))
    ));
    let _ = other;
}

// --- rule files ------------------------------------------------------------------

const READ: &str = "/api/v1/admin/rule-file-readings";
const IMPORT: &str = "/api/v1/admin/rule-file-imports";

fn new_format(key: &str, name: &str) -> Value {
    json!({"ref": key, "format": format(name)})
}

async fn names(app: &axum::Router, what: &str) -> Vec<String> {
    let (_, list) = call(
        app,
        Method::GET,
        &format!("/api/v1/admin/{what}"),
        None,
        ADMIN,
    )
    .await;
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap().to_string())
        .collect()
}

/// The export of one server, read and stored on another, gives the same
/// export there.
#[tokio::test]
async fn an_export_can_be_imported_on_another_server() {
    let (db, other_db) = (dbtest::open_test_db().await, dbtest::open_test_db().await);
    let app = router(Store::new(db.db().clone()));
    let other = router(Store::new(other_db.db().clone()));
    let hdr = make_format(&app, "HDR").await;
    make_format(&app, "Unused").await;
    let mut body = scored_profile("HD", json!([{"format": hdr, "score": 25}]));
    body["sizes"] = json!([{"quality": "sdtv", "min": 1.0, "preferred": null, "max": 20.0}]);
    let (_, made) = call(
        &app,
        Method::POST,
        "/api/v1/admin/quality-profiles",
        Some(body),
        ADMIN,
    )
    .await;
    call(
        &app,
        Method::PUT,
        "/api/v1/admin/qualities/dvd",
        Some(json!({"min": 1.0, "preferred": null, "max": 9.0})),
        ADMIN,
    )
    .await;
    call(
        &app,
        Method::PUT,
        "/api/v1/admin/qualities/dvd/title",
        Some(json!({"title": "Disc"})),
        ADMIN,
    )
    .await;

    let id = made["id"].as_str().unwrap();
    for kind in [
        format!("quality-profiles?ids={id}"),
        "quality-definitions".to_string(),
    ] {
        let url = format!("/api/v1/admin/rule-files/{kind}");
        let (status, file) = call(&app, Method::GET, &url, None, ADMIN).await;
        assert_eq!(status, StatusCode::OK, "{file}");
        let name = kind.split('?').next().unwrap();
        assert_eq!(file["kownip"], name);
        assert_eq!(file["version"], 1);
        let (status, reading) = call(
            &other,
            Method::POST,
            READ,
            Some(json!({"kind": name, "text": file.to_string()})),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{reading}");
        let pick = |list: &str, take: fn(&Value) -> Value| -> Vec<Value> {
            reading[list].as_array().unwrap().iter().map(take).collect()
        };
        let body = json!({
            "formats": pick("formats", |f| json!({"ref": f["ref"], "format": f["format"]})),
            "profiles": pick("profiles", |p| p["profile"].clone()),
            "qualities": pick("qualities", |q| json!({
                "quality": q["quality"], "limits": q["limits"], "title": q["title"],
            })),
        });
        let (status, stored) = call(&other, Method::POST, IMPORT, Some(body), ADMIN).await;
        assert_eq!(status, StatusCode::OK, "{stored}");
        let url = format!("/api/v1/admin/rule-files/{name}");
        let (_, again) = call(&other, Method::GET, &url, None, ADMIN).await;
        assert_eq!(again, file);
    }
    // The profile brought the format it scores, and only that one.
    assert_eq!(names(&other, "custom-formats").await, ["HDR"]);
    // Values equal to the built-in ones are not a change.
    let (_, list) = call(&other, Method::GET, "/api/v1/admin/qualities", None, ADMIN).await;
    let changed: Vec<_> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|q| q["customized"] == true)
        .map(|q| q["key"].clone())
        .collect();
    assert_eq!(changed, ["dvd"]);
}

#[tokio::test]
async fn an_import_stores_all_of_it_or_nothing() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    make_format(&app, "Taken").await;
    let profiles = "/api/v1/admin/quality-profiles";
    call(&app, Method::POST, profiles, Some(profile("HD")), ADMIN).await;
    let dvd = json!({"quality": "dvd", "title": "Disc"});
    let scored =
        |name: &str, format: &str| scored_profile(name, json!([{"format": format, "score": 5}]));
    let rows = [
        (
            json!({"formats": [new_format("a", "New"), new_format("b", "taken")],
                   "profiles": [scored("P", "a")], "qualities": [dvd]}),
            StatusCode::CONFLICT,
            "format_name_taken",
            "taken",
        ),
        (
            json!({"formats": [new_format("a", "New")],
                   "profiles": [scored("P", "a"), scored("hd", "a")], "qualities": [dvd]}),
            StatusCode::CONFLICT,
            "profile_name_taken",
            "hd",
        ),
        (
            json!({"formats": [new_format("a", "New"), {"ref": "b", "format":
                      {"name": "Bad", "conditions": [{"type": "title", "pattern": "("}]}}],
                   "qualities": [dvd]}),
            StatusCode::BAD_REQUEST,
            "invalid_format",
            "Bad",
        ),
        (
            json!({"formats": [new_format("a", "New")],
                   "profiles": [{"name": "Empty", "items": [], "cutoff": 0, "upgrade_allowed": true}]}),
            StatusCode::BAD_REQUEST,
            "invalid_profile",
            "Empty",
        ),
    ];
    for (body, want, code, name) in rows {
        let (status, err) = call(&app, Method::POST, IMPORT, Some(body), ADMIN).await;
        assert_eq!(status, want, "{err}");
        assert_eq!(err["error"]["code"], code);
        assert_eq!(err["error"]["details"]["name"], name);
    }
    let bad = [
        (
            json!({"formats": [new_format("a", "New")], "profiles": [scored("P", "gone")]}),
            "unknown_format",
        ),
        (
            json!({"formats": [new_format("a", "New")], "qualities": [
                {"quality": "dvd", "limits": {"min": 5.0, "preferred": null, "max": 1.0}}]}),
            "invalid_size_limits",
        ),
        (
            json!({"formats": [new_format("a", "New")],
                   "qualities": [{"quality": "dvd", "title": "x".repeat(101)}]}),
            "invalid_title",
        ),
        (
            json!({"formats": [new_format("a", "New"), new_format("a", "Newer")]}),
            "invalid_rule_file",
        ),
        (json!({}), "invalid_rule_file"),
    ];
    for (body, code) in bad {
        let (status, err) = call(&app, Method::POST, IMPORT, Some(body), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
        assert_eq!(err["error"]["code"], code);
    }
    // Nothing of any of them is stored.
    assert_eq!(names(&app, "custom-formats").await, ["Taken"]);
    assert_eq!(names(&app, "quality-profiles").await, ["HD"]);
    let (_, list) = call(&app, Method::GET, "/api/v1/admin/qualities", None, ADMIN).await;
    assert!(list["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|q| q["title"] == q["name"]));
}

#[tokio::test]
async fn a_reading_stores_nothing_and_a_refusal_says_why() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let read = |kind: &'static str, text: String| {
        call(
            &app,
            Method::POST,
            READ,
            Some(json!({"kind": kind, "text": text})),
            ADMIN,
        )
    };
    let sonarr = json!({"name": "Season pack", "includeCustomFormatWhenRenaming": false,
        "specifications": [{"name": "Pack", "implementation": "ReleaseTypeSpecification",
            "negate": false, "required": false, "fields": {"value": 3}}]});
    let (status, reading) = read("custom-formats", sonarr.to_string()).await;
    assert_eq!(status, StatusCode::OK, "{reading}");
    assert_eq!(reading["app"], "sonarr");
    assert_eq!(reading["formats"][0]["state"], "new");
    assert!(names(&app, "custom-formats").await.is_empty());

    let (status, err) = read("quality-profiles", sonarr.to_string()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "invalid_rule_file");
    assert_eq!(err["error"]["details"]["reason"], "wrong_kind");
    assert_eq!(err["error"]["details"]["kind"], "custom-formats");
    assert_eq!(
        err["error"]["message"],
        "This file holds custom formats. Import it on the Formats page."
    );
    let (_, err) = read("custom-formats", "{".into()).await;
    assert_eq!(err["error"]["details"]["reason"], "not_json");

    // The size limit of every request holds for the text.
    let (status, err) = read("custom-formats", "a".repeat(api::MAX_BODY_BYTES)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{err}");
}

#[tokio::test]
async fn an_export_holds_what_was_asked_for() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let a = make_format(&app, "A").await;
    make_format(&app, "B").await;
    let c = make_format(&app, "C").await;
    let get = |query: String| {
        let app = &app;
        async move {
            let url = format!("/api/v1/admin/rule-files/{query}");
            call(app, Method::GET, &url, None, ADMIN).await
        }
    };
    let count = |file: &Value| file["formats"].as_array().unwrap().len();
    assert_eq!(count(&get("custom-formats".into()).await.1), 3);
    let (_, two) = get(format!("custom-formats?ids={a},{c}")).await;
    assert_eq!(two["formats"][0]["name"], "A");
    assert_eq!(two["formats"][1]["name"], "C");
    assert!(two["formats"][0].get("id").is_none());
    for missing in [
        "custom-formats?ids=nope",
        "quality-profiles?ids=nope",
        "moons",
    ] {
        assert_eq!(get(missing.into()).await.0, StatusCode::NOT_FOUND);
    }
    // Administrators only.
    for (method, url, body) in [
        (Method::GET, "/api/v1/admin/rule-files/custom-formats", None),
        (
            Method::POST,
            READ,
            Some(json!({"kind": "custom-formats", "text": ""})),
        ),
        (Method::POST, IMPORT, Some(json!({}))),
    ] {
        let (status, _) = call(&app, method.clone(), url, body.clone(), Some(false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{url}");
        let (status, _) = call(&app, method, url, body, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{url}");
    }
}

#[tokio::test]
async fn the_test_route_takes_the_original_language() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let draft =
        json!({"name": "Original", "conditions": [{"type": "language", "value": "original"}]});
    let test = |name: &'static str, language: Value| {
        let body = json!({"name": name, "format": draft, "original_language": language});
        let url = "/api/v1/admin/custom-format-tests";
        call(&app, Method::POST, url, Some(body), ADMIN)
    };
    let (status, got) = test("Film.2021.1080p.WEB-DL-GRP", json!("Japanese")).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["parsed"]["languages"], json!(["Japanese"]));
    assert_eq!(got["draft_matches"], true);
    let (_, got) = test("Film.2021.FRENCH.1080p.WEB-DL-GRP", json!("Japanese")).await;
    assert_eq!(got["parsed"]["languages"], json!(["French"]));
    assert_eq!(got["draft_matches"], false);
    // A name with no language is in the original one, also when nobody knows which that is
    // (`Test::OriginalLanguage` in moss-release).
    let (_, got) = test("Film.2021.1080p.WEB-DL-GRP", Value::Null).await;
    assert_eq!(got["parsed"]["languages"], json!([]));
    assert_eq!(got["draft_matches"], true);
    let (_, got) = test("Film.2021.FRENCH.1080p.WEB-DL-GRP", Value::Null).await;
    assert_eq!(got["draft_matches"], false);
    let (status, err) = test("Film", json!("Klingon")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["details"]["field"], "original_language");
}

#[tokio::test]
async fn there_is_one_limit_for_all_formats_by_every_way_in() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    let app = router(store.clone());
    let wide = |name: String, count: usize| {
        let one = json!({"type": "resolution", "value": 1080});
        json!({"name": name, "conditions": vec![one; count]})
    };
    let full: Vec<Value> = (0..50)
        .map(|n| json!({"ref": n.to_string(), "format": wide(format!("W{n}"), 200)}))
        .collect();
    let (status, body) = call(
        &app,
        Method::POST,
        IMPORT,
        Some(json!({ "formats": full })),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let url = "/api/v1/admin/custom-formats";
    let (status, err) = call(&app, Method::POST, url, Some(wide("More".into(), 1)), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["error"]["code"], "invalid_format");
    assert_eq!(err["error"]["details"]["reason"], "no_room");
    let file = json!({"formats": [{"ref": "a", "format": wide("More".into(), 1)}]});
    let (status, err) = call(&app, Method::POST, IMPORT, Some(file), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["error"]["code"], "invalid_rule_file");
    assert_eq!(err["error"]["details"]["reason"], "no_room");
}

/// The request the Presets dialog sends for the whole preset.
fn take_all(reading: &Value) -> Value {
    let formats: Vec<Value> = reading["formats"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["state"] == "new")
        .map(|f| json!({"ref": f["ref"], "format": f["format"], "guide_id": f["guide_id"]}))
        .collect();
    let mut profile = reading["profiles"][0]["profile"].clone();
    for score in profile["scores"].as_array_mut().unwrap() {
        let all = reading["formats"].as_array().unwrap();
        let format = all.iter().find(|f| f["ref"] == score["format"]).unwrap();
        if let Some(id) = format["existing_id"].as_str() {
            score["format"] = id.into();
        }
    }
    profile["guide_id"] = reading["profiles"][0]["guide_id"].clone();
    json!({"formats": formats, "profiles": [profile]})
}

#[tokio::test]
async fn a_preset_is_listed_read_and_stored_with_its_origin() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let get = |url: String| {
        let app = &app;
        async move { call(app, Method::GET, &url, None, ADMIN).await }
    };
    const PRESETS: &str = "/api/v1/admin/rule-presets";
    let (status, list) = get(PRESETS.into()).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["source"]["guide"], "trash");
    let items = list["items"].as_array().unwrap();
    let preset = items
        .iter()
        .find(|p| p["name"] == "HD Bluray + WEB" && p["kind"] == "movies")
        .unwrap();
    let uri = format!("{PRESETS}/{}", preset["id"].as_str().unwrap());
    let (status, read) = get(uri.clone()).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert!(
        names(&app, "custom-formats").await.is_empty(),
        "stores nothing"
    );

    let body = take_all(&read["reading"]);
    let (status, done) = call(&app, Method::POST, IMPORT, Some(body), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["formats"], 71);
    let origin = json!({"guide": "trash", "commit": list["source"]["commit"],
        "date": list["source"]["date"], "changed": false, "newer": false});
    let (_, formats) = get("/api/v1/admin/custom-formats".into()).await;
    let formats = formats["items"].as_array().unwrap();
    assert!(formats.iter().all(|f| f["origin"] == origin));
    let (_, profiles) = get("/api/v1/admin/quality-profiles".into()).await;
    let mut profile = profiles["items"][0].clone();
    assert_eq!(profile["origin"], origin);

    // A second time: all of it is here, and the profile gets a free name.
    let (_, again) = get(uri.clone()).await;
    let all = again["reading"]["formats"].as_array().unwrap();
    assert!(all
        .iter()
        .all(|f| f["state"] == "same" && !f["existing_id"].is_null()));
    let draft = &again["reading"]["profiles"][0]["profile"];
    assert_eq!(draft["name"], "HD Bluray + WEB (2)");

    // A change keeps the origin and says so.
    let fields = ["id", "origin", "created_at", "updated_at"];
    let profile_url = format!(
        "/api/v1/admin/quality-profiles/{}",
        profile["id"].as_str().unwrap()
    );
    let map = profile.as_object_mut().unwrap();
    for key in fields {
        map.remove(key);
    }
    profile["name"] = "Films".into();
    let (status, put) = call(
        &app,
        Method::PUT,
        &profile_url,
        Some(profile.clone()),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["origin"], origin, "a new name is no change");
    profile["upgrade_allowed"] = (!profile["upgrade_allowed"].as_bool().unwrap()).into();
    let (_, put) = call(&app, Method::PUT, &profile_url, Some(profile), ADMIN).await;
    assert_eq!(put["origin"]["changed"], true);

    let mut format = formats[0].clone();
    let id = format["id"].as_str().unwrap().to_string();
    let format_url = format!("/api/v1/admin/custom-formats/{id}");
    let map = format.as_object_mut().unwrap();
    for key in fields {
        map.remove(key);
    }
    format["conditions"].as_array_mut().unwrap()[0]["negate"] = true.into();
    format["conditions"].as_array_mut().unwrap()[0]["required"] = true.into();
    let (status, put) = call(&app, Method::PUT, &format_url, Some(format), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["origin"]["changed"], true);
    let (_, again) = get(uri).await;
    let all = again["reading"]["formats"].as_array().unwrap();
    let changed: Vec<&Value> = all.iter().filter(|f| f["state"] != "same").collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["state"], "changed");
    assert_eq!(changed[0]["existing_id"], id.as_str());

    // A file does not say where its formats came from.
    let (_, file) = get("/api/v1/admin/rule-files/custom-formats".into()).await;
    assert!(file["formats"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f.get("origin").is_none()));
}

#[tokio::test]
async fn an_origin_comes_only_from_the_guide_of_this_server() {
    let db = dbtest::open_test_db().await;
    let app = router(Store::new(db.db().clone()));
    let (_, made) = call(
        &app,
        Method::POST,
        "/api/v1/admin/custom-formats",
        Some(format("Mine")),
        ADMIN,
    )
    .await;
    assert_eq!(made["origin"], Value::Null);
    let mut unknown = new_format("a", "New");
    unknown["guide_id"] = "nothing".into();
    let mut profile = profile("P");
    profile["guide_id"] = "nothing".into();
    for body in [
        json!({"formats": [unknown]}),
        json!({"profiles": [profile]}),
    ] {
        let (status, err) = call(&app, Method::POST, IMPORT, Some(body), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
        assert_eq!(err["error"]["code"], "invalid_rule_file");
        assert_eq!(err["error"]["details"]["reason"], "unknown_guide_id");
    }
    for uri in ["/api/v1/admin/rule-presets", "/api/v1/admin/rule-presets/x"] {
        let (status, _) = call(&app, Method::GET, uri, None, Some(false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
    let (status, _) = call(
        &app,
        Method::GET,
        "/api/v1/admin/rule-presets/x",
        None,
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
