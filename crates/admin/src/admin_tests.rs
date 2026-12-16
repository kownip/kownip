//! The user and access admin routes, checked against Go's answers as the
//! parity harness recorded them (`go-final:parity/recordings/sqlite/recording.json`):
//! status, body shape and error codes. The Go packages had no unit tests of
//! their own.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use http::{Method, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use moss_accounts::access;
use moss_accounts::users;
use moss_platform::api;
use moss_platform::db::dbtest;

use super::accessadmin::Handler as AccessAdmin;
use super::useradmin::Handler as UserAdmin;

struct Env {
    router: axum::routing::Router,
    users: Arc<users::Service>,
    db: dbtest::TestDb,
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let users = Arc::new(users::Service::new(users::Store::new(db.db().clone())));
    let access = Arc::new(access::Service::new(
        access::Store::new(db.db().clone()),
        Arc::clone(&users),
    ));
    let mut mux = api::Mux::new();
    UserAdmin::new(Arc::clone(&users), Arc::clone(&access))
        .with_history(moss_playback::history::Store::new(db.db().clone()))
        .with_preferences(moss_accounts::preferences::Store::new(
            db.db().clone(),
            None,
        ))
        .routes(&mut mux);
    AccessAdmin::new(Arc::clone(&access)).routes(&mut mux);
    let router = moss_catalog::testing::with_users(mux.router());
    Env { router, users, db }
}

struct Reply {
    status: StatusCode,
    body: Value,
}

impl Env {
    async fn call(&self, method: Method, target: &str, body: Option<Value>) -> Reply {
        self.call_as(true, method, target, body).await
    }

    async fn call_as(
        &self,
        admin: bool,
        method: Method,
        target: &str,
        body: Option<Value>,
    ) -> Reply {
        let text = body.map(|value| value.to_string());
        let mut builder = Request::builder()
            .method(method)
            .uri(target)
            .header("X-User", "root");
        if admin {
            builder = builder.header("X-Admin", "1");
        }
        if text.is_some() {
            builder = builder.header(http::header::CONTENT_TYPE, "application/json");
        }
        let request = builder
            .body(Body::from(text.unwrap_or_default()))
            .expect("request");
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        }
    }

    async fn get(&self, target: &str) -> Reply {
        self.call(Method::GET, target, None).await
    }

    async fn post(&self, target: &str, body: Value) -> Reply {
        self.call(Method::POST, target, Some(body)).await
    }

    async fn patch(&self, target: &str, body: Value) -> Reply {
        self.call(Method::PATCH, target, Some(body)).await
    }

    async fn put(&self, target: &str, body: Value) -> Reply {
        self.call(Method::PUT, target, Some(body)).await
    }

    async fn library(&self, id: &str) {
        let now = moss_platform::timestamp::Timestamp::now().0;
        self.db
            .db()
            .query(
                "INSERT INTO libraries (id, name, kind, storage_type, root_path, created_at, updated_at) \
                 VALUES (?, ?, 'movies', 'local', ?, ?, ?)",
            )
            .bind(id.to_string())
            .bind(format!("Library {id}"))
            .bind(format!("/{id}"))
            .bind(now)
            .bind(now)
            .execute(self.db.db())
            .await
            .expect("insert library");
    }
}

fn error_code(reply: &Reply) -> String {
    reply.body["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

// --- users ------------------------------------------------------------

#[tokio::test]
async fn users_list_create_and_detail() {
    let env = env().await;
    let admin = env
        .users
        .create("admin", "Admin", "correct horse battery", true)
        .await
        .expect("admin");

    // GET /api/v1/admin/users
    let reply = env.get("/api/v1/admin/users").await;
    assert_eq!(reply.status, StatusCode::OK);
    let items = reply.body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item["id"], admin.id);
    assert_eq!(item["username"], "admin");
    assert_eq!(item["display_name"], "Admin");
    assert_eq!(item["is_admin"], true);
    assert_eq!(item["disabled"], false);
    assert!(item["created_at"].is_string());
    assert!(item["updated_at"].is_string());
    assert!(item["last_seen_at"].is_null(), "a user who never signed in");
    assert_eq!(item["library_ids"], json!([]));
    assert!(reply.body["next_cursor"].is_null());

    // POST /api/v1/admin/users: 201 and the body of the created user.
    let reply = env
        .post(
            "/api/v1/admin/users",
            json!({"username": "viewer", "display_name": "Viewer", "password": "correct horse battery"}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let viewer = reply.body["id"].as_str().expect("id").to_string();
    assert_eq!(reply.body["username"], "viewer");
    assert_eq!(reply.body["display_name"], "Viewer");
    assert_eq!(reply.body["is_admin"], false);
    assert_eq!(reply.body["library_ids"], json!([]));

    // Duplicate: 409 username_taken.
    let reply = env
        .post(
            "/api/v1/admin/users",
            json!({"username": "viewer", "display_name": "Viewer", "password": "correct horse battery"}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(error_code(&reply), "username_taken");
    assert_eq!(
        reply.body["error"]["message"],
        "that username is already in use"
    );

    // A short password: 400 invalid_user naming the field.
    let reply = env
        .post(
            "/api/v1/admin/users",
            json!({"username": "weak", "display_name": "Weak", "password": "short"}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&reply), "invalid_user");
    assert_eq!(reply.body["error"]["details"]["field"], "password");
    // Go passes the users error's own text, prefix included (parity #221).
    assert_eq!(
        reply.body["error"]["message"],
        "users: invalid password: at least 12 characters"
    );

    // GET /api/v1/admin/users/{id}
    let reply = env.get(&format!("/api/v1/admin/users/{viewer}")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["id"], viewer);
    assert!(reply.body["last_seen_at"].is_null());

    // An unknown user: 404 with Go's message.
    let reply = env.get("/api/v1/admin/users/unknown").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&reply), "not_found");
    assert_eq!(reply.body["error"]["message"], "no such user");

    // PATCH /api/v1/admin/users/{id}
    let reply = env
        .patch(
            &format!("/api/v1/admin/users/{viewer}"),
            json!({"display_name": "Viewer One"}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["display_name"], "Viewer One");

    // A field outside the patch shape: Go's decoder refuses it.
    let reply = env
        .patch(
            &format!("/api/v1/admin/users/{viewer}"),
            json!({"username": "renamed"}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&reply), "invalid_json");

    // Disabling the last administrator: 409 last_admin.
    let reply = env
        .patch(
            &format!("/api/v1/admin/users/{}", admin.id),
            json!({"disabled": true}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(error_code(&reply), "last_admin");

    // A patch on an unknown user: 404.
    let reply = env
        .patch("/api/v1/admin/users/unknown", json!({"disabled": true}))
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&reply), "not_found");
}

// --- library grants ---------------------------------------------------

#[tokio::test]
async fn library_grants() {
    let env = env().await;
    let viewer = env
        .users
        .create("viewer", "Viewer", "correct horse battery", false)
        .await
        .expect("viewer");
    env.library("lib1").await;
    let unknown = "unknown";

    // GET /api/v1/admin/libraries/{id}/access
    let reply = env.get("/api/v1/admin/libraries/lib1/access").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, json!({"user_ids": []}));

    // PUT /api/v1/admin/libraries/{id}/access
    let reply = env
        .put(
            "/api/v1/admin/libraries/lib1/access",
            json!({"user_ids": [viewer.id]}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, json!({"user_ids": [viewer.id]}));
    let reply = env.get("/api/v1/admin/libraries/lib1/access").await;
    assert_eq!(reply.body, json!({"user_ids": [viewer.id]}));

    // User view reflects the grant.
    let reply = env
        .get(&format!("/api/v1/admin/users/{}/libraries", viewer.id))
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, json!({"library_ids": ["lib1"]}));

    // PUT /api/v1/admin/users/{id}/libraries
    let reply = env
        .put(
            &format!("/api/v1/admin/users/{}/libraries", viewer.id),
            json!({"library_ids": []}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, json!({"library_ids": []}));
    let reply = env.get("/api/v1/admin/libraries/lib1/access").await;
    assert_eq!(reply.body, json!({"user_ids": []}));

    // An omitted list would wipe the grants, so it is refused.
    let reply = env
        .put(
            &format!("/api/v1/admin/users/{}/libraries", viewer.id),
            json!({}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&reply), "invalid_access");
    assert_eq!(reply.body["error"]["details"]["field"], "library_ids");

    let reply = env
        .put("/api/v1/admin/libraries/lib1/access", json!({}))
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.body["error"]["details"]["field"], "user_ids");

    // An unknown library: 404 with Go's message.
    let reply = env
        .get(&format!("/api/v1/admin/libraries/{unknown}/access"))
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(reply.body["error"]["message"], "not found");
    assert_eq!(
        reply.body["error"]["details"],
        json!({"resource": "library", "id": unknown})
    );
}

// --- the user page's reads --------------------------------------------

async fn session(env: &Env, user: &str, id: &str, ip: &str, client: &str, start: i64, seen: i64) {
    let row = moss_playback::history::Row {
        session_id: id.into(),
        user_id: user.into(),
        owner_kind: "movie".into(),
        owner_id: "m1".into(),
        library_id: "l1".into(),
        file_id: "f1".into(),
        client_name: client.into(),
        mode: "remux".into(),
        started_at: moss_platform::timestamp::Timestamp(start),
        last_seen_at: moss_platform::timestamp::Timestamp(seen),
        client_ip: ip.into(),
        remote: ip.starts_with("203."),
        ..Default::default()
    };
    moss_playback::history::Store::new(env.db.db().clone())
        .save(&row)
        .await
        .expect("save row");
}

async fn user_id(env: &Env, name: &str, password: &str) -> String {
    env.users
        .create(name, name, password, false)
        .await
        .expect("create user")
        .id
}

#[tokio::test]
async fn has_password_is_false_without_a_credentials_row() {
    let env = env().await;
    let with = user_id(&env, "with", "correct horse battery").await;
    let without = user_id(&env, "without", "correct horse battery").await;
    env.db
        .db()
        .query("DELETE FROM credentials WHERE user_id = ?")
        .bind(without.clone())
        .execute(env.db.db())
        .await
        .expect("delete credentials");
    assert_eq!(
        env.get(&format!("/api/v1/admin/users/{with}")).await.body["has_password"],
        true
    );
    assert_eq!(
        env.get(&format!("/api/v1/admin/users/{without}"))
            .await
            .body["has_password"],
        false
    );
    let list = env.get("/api/v1/admin/users").await;
    for item in list.body["items"].as_array().unwrap() {
        assert_eq!(item["has_password"], item["id"] == with.as_str());
    }
}

#[tokio::test]
async fn addresses_group_per_ip_and_never_mix_users() {
    let env = env().await;
    let a = user_id(&env, "alice", "correct horse battery").await;
    let b = user_id(&env, "bob", "correct horse battery").await;
    session(&env, &a, "s1", "10.0.0.1", "Old TV", 100, 150).await;
    session(&env, &a, "s2", "10.0.0.1", "New TV", 200, 250).await;
    // Same start: the greater session id is the latest.
    session(&env, &a, "s3", "10.0.0.1", "Tie TV", 200, 220).await;
    session(&env, &a, "s4", "203.0.113.9", "Phone", 50, 400).await;
    session(&env, &a, "s5", "", "No address", 60, 900).await;
    session(&env, &b, "s6", "10.0.0.7", "Bob TV", 10, 20).await;

    let reply = env.get(&format!("/api/v1/admin/users/{a}/addresses")).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        reply.body,
        json!({"items": [
            {"address": "203.0.113.9", "remote": true, "sessions": 1,
             "first_seen_at": reply.body["items"][0]["first_seen_at"],
             "last_seen_at": reply.body["items"][0]["last_seen_at"], "client_name": "Phone"},
            {"address": "10.0.0.1", "remote": false, "sessions": 3,
             "first_seen_at": reply.body["items"][1]["first_seen_at"],
             "last_seen_at": reply.body["items"][1]["last_seen_at"], "client_name": "Tie TV"},
        ]})
    );
    let moss_time =
        |ms: i64| serde_json::to_value(moss_platform::timestamp::Timestamp(ms)).unwrap();
    assert_eq!(reply.body["items"][1]["first_seen_at"], moss_time(100));
    assert_eq!(reply.body["items"][1]["last_seen_at"], moss_time(250));

    let other = env.get(&format!("/api/v1/admin/users/{b}/addresses")).await;
    assert_eq!(other.body["items"].as_array().unwrap().len(), 1);
    assert_eq!(other.body["items"][0]["address"], "10.0.0.7");
}

#[tokio::test]
async fn addresses_stop_at_one_hundred_latest_first() {
    let env = env().await;
    let u = user_id(&env, "alice", "correct horse battery").await;
    for n in 0..101 {
        session(
            &env,
            &u,
            &format!("s{n:03}"),
            &format!("10.1.0.{n}"),
            "TV",
            n,
            n,
        )
        .await;
    }
    let reply = env.get(&format!("/api/v1/admin/users/{u}/addresses")).await;
    let items = reply.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 100);
    assert_eq!(items[0]["address"], "10.1.0.100");
    assert_eq!(items[99]["address"], "10.1.0.1");
}

#[tokio::test]
async fn the_user_page_reads_need_an_admin_and_a_known_user() {
    let env = env().await;
    let u = user_id(&env, "alice", "correct horse battery").await;
    for tail in ["addresses", "preferences"] {
        let target = format!("/api/v1/admin/users/{u}/{tail}");
        let denied = env.call_as(false, Method::GET, &target, None).await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN, "{tail}");
        let missing = env.get(&format!("/api/v1/admin/users/nobody/{tail}")).await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND, "{tail}");
        assert_eq!(error_code(&missing), "not_found");
    }
}

#[tokio::test]
async fn preferences_list_by_key_hide_searches_and_count_title_keys() {
    let env = env().await;
    let a = user_id(&env, "alice", "correct horse battery").await;
    let b = user_id(&env, "bob", "correct horse battery").await;
    let store = moss_accounts::preferences::Store::new(env.db.db().clone(), None);
    let put = |user: &str, key: &str, value: &str| {
        let (user, key, value) = (user.to_string(), key.to_string(), value.to_string());
        let store = store.clone();
        async move { store.put(&user, &key, &value).await.expect("put") }
    };
    put(&a, "playback", r#"{"version":1,"seek_seconds":15}"#).await;
    put(&a, "appearance", r#"{"version":1,"scheme":"dark"}"#).await;
    put(&a, "recent-searches", r#"{"version":1,"items":["secret"]}"#).await;
    put(&a, "item-subtitle-x1", r#"{"version":1}"#).await;
    put(&a, "item-subtitle-x2", r#"{"version":1}"#).await;
    put(&a, "series-playback-s1", r#"{"version":1}"#).await;
    put(&b, "browse", r#"{"version":1}"#).await;
    put(&b, "item-subtitle-y1", r#"{"version":1}"#).await;

    let reply = env
        .get(&format!("/api/v1/admin/users/{a}/preferences"))
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let keys: Vec<&str> = reply.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["appearance", "playback"]);
    assert_eq!(reply.body["items"][1]["value"]["seek_seconds"], 15);
    assert!(reply.body["items"][0]["updated_at"].is_string());
    assert_eq!(reply.body["title_count"], 3);

    let other = env
        .get(&format!("/api/v1/admin/users/{b}/preferences"))
        .await;
    assert_eq!(other.body["items"].as_array().unwrap().len(), 1);
    assert_eq!(other.body["title_count"], 1);
}
