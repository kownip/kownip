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

use crate::accounts::access;
use crate::accounts::users;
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
    UserAdmin::new(Arc::clone(&users), Arc::clone(&access)).routes(&mut mux);
    AccessAdmin::new(Arc::clone(&access)).routes(&mut mux);
    let router = crate::catalog::tests::with_users(mux.router());
    Env { router, users, db }
}

struct Reply {
    status: StatusCode,
    body: Value,
    raw: String,
}

impl Env {
    async fn call(&self, method: Method, target: &str, body: Option<Value>) -> Reply {
        let text = body.map(|value| value.to_string());
        let mut builder = Request::builder()
            .method(method)
            .uri(target)
            .header("X-User", "root")
            .header("X-Admin", "1");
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
        let raw = String::from_utf8_lossy(&bytes).into_owned();
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            raw,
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

    async fn delete(&self, target: &str) -> Reply {
        self.call(Method::DELETE, target, None).await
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
    assert_eq!(item["role_ids"], json!([]));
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
    assert_eq!(reply.body["role_ids"], json!([]));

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

#[tokio::test]
async fn users_page_with_the_cursor() {
    let env = env().await;
    env.users
        .create("admin", "Admin", "correct horse battery", true)
        .await
        .expect("admin");
    env.users
        .create("viewer", "Viewer", "correct horse battery", false)
        .await
        .expect("viewer");

    let reply = env.get("/api/v1/admin/users?limit=1").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(reply.body["items"][0]["username"], "admin");
    let cursor = reply.body["next_cursor"].as_str().expect("cursor");
    assert_eq!(
        cursor, "YWRtaW4",
        "the cursor is the raw-URL base64 of the last username"
    );

    let reply = env
        .get(&format!("/api/v1/admin/users?limit=1&cursor={cursor}"))
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["items"][0]["username"], "viewer");
    assert!(reply.body["next_cursor"].is_null());

    for (query, code) in [
        ("?limit=0", "invalid_limit"),
        ("?limit=201", "invalid_limit"),
        ("?limit=two", "invalid_limit"),
        ("?cursor=!!notbase64", "invalid_cursor"),
    ] {
        let reply = env.get(&format!("/api/v1/admin/users{query}")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(error_code(&reply), code, "{query}");
    }
    let reply = env.get("/api/v1/admin/users?limit=0").await;
    assert_eq!(
        reply.body["error"]["message"],
        "limit must be between 1 and 200"
    );
    let reply = env.get("/api/v1/admin/users?cursor=!!notbase64").await;
    assert_eq!(reply.body["error"]["message"], "cursor is malformed");
}

#[tokio::test]
async fn users_list_stays_admin_only() {
    let env = env().await;
    let mut request = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/admin/users")
        .header("X-User", "viewer")
        .body(Body::empty())
        .expect("request");
    // A signed-in user who is not an administrator.
    moss_platform::identity::with_user(
        request.extensions_mut(),
        moss_platform::identity::User {
            id: "viewer".to_string(),
            username: "viewer".to_string(),
            display_name: "Viewer".to_string(),
            is_admin: false,
        },
    );
    let response = env.router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"]["code"], "forbidden");

    let mut request = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/admin/users")
        .body(Body::empty())
        .expect("request");
    request.extensions_mut().clear();
    let response = env.router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"]["code"], "unauthenticated");
}

// --- roles and grants -------------------------------------------------

#[tokio::test]
async fn roles_and_grants() {
    let env = env().await;
    let viewer = env
        .users
        .create("viewer", "Viewer", "correct horse battery", false)
        .await
        .expect("viewer");
    env.library("lib1").await;
    let unknown = "unknown";

    // GET /api/v1/admin/roles: an empty list is [].
    let reply = env.get("/api/v1/admin/roles").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["items"], json!([]));

    // POST /api/v1/admin/roles
    let reply = env
        .post("/api/v1/admin/roles", json!({"name": "viewers"}))
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let role = reply.body["id"].as_str().expect("id").to_string();
    assert_eq!(reply.body["name"], "viewers");
    assert_eq!(reply.body["member_count"], 0);
    assert_eq!(reply.body["library_ids"], json!([]));
    assert!(reply.body["created_at"].is_string());

    // Duplicate: 409 role_name_taken.
    let reply = env
        .post("/api/v1/admin/roles", json!({"name": "viewers"}))
        .await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(error_code(&reply), "role_name_taken");
    assert_eq!(
        reply.body["error"]["message"],
        "that role name is already in use"
    );

    // An invalid name: 400 invalid_role with the field.
    let reply = env
        .post("/api/v1/admin/roles", json!({"name": "Not Valid"}))
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&reply), "invalid_role");
    assert_eq!(reply.body["error"]["details"]["field"], "name");

    // PATCH /api/v1/admin/roles/{id}
    let reply = env
        .patch(
            &format!("/api/v1/admin/roles/{role}"),
            json!({"name": "viewers-renamed"}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["name"], "viewers-renamed");

    // GET /api/v1/admin/users/{id}/roles
    let reply = env
        .get(&format!("/api/v1/admin/users/{}/roles", viewer.id))
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["role_ids"], json!([]));

    // PUT /api/v1/admin/users/{id}/roles
    let reply = env
        .put(
            &format!("/api/v1/admin/users/{}/roles", viewer.id),
            json!({"role_ids": [role]}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["role_ids"], json!([role]));

    // The role now reports its member.
    let reply = env.get("/api/v1/admin/roles").await;
    assert_eq!(reply.body["items"][0]["member_count"], 1);

    // An omitted list would wipe the grants, so it is refused.
    let reply = env
        .put(
            &format!("/api/v1/admin/users/{}/roles", viewer.id),
            json!({}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&reply), "invalid_access");
    assert_eq!(reply.body["error"]["details"]["field"], "role_ids");

    // GET /api/v1/admin/libraries/{id}/access
    let reply = env.get("/api/v1/admin/libraries/lib1/access").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, json!({"role_ids": [], "user_ids": []}));

    // PUT /api/v1/admin/libraries/{id}/access
    let reply = env
        .put(
            "/api/v1/admin/libraries/lib1/access",
            json!({"role_ids": [role], "user_ids": []}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, json!({"role_ids": [role], "user_ids": []}));
    let reply = env.get("/api/v1/admin/libraries/lib1/access").await;
    assert_eq!(reply.body, json!({"role_ids": [role], "user_ids": []}));

    // Both lists are required.
    let reply = env
        .put(
            "/api/v1/admin/libraries/lib1/access",
            json!({"role_ids": []}),
        )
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

    // DELETE /api/v1/admin/roles/{id} is 204, then 404.
    let reply = env.delete(&format!("/api/v1/admin/roles/{role}")).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(reply.raw.is_empty(), "a 204 carries no body");
    let reply = env.delete(&format!("/api/v1/admin/roles/{role}")).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&reply), "not_found");

    // The user's role is gone with the role.
    let reply = env
        .get(&format!("/api/v1/admin/users/{}/roles", viewer.id))
        .await;
    assert_eq!(reply.body["role_ids"], json!([]));
}

#[tokio::test]
async fn users_take_an_email_and_verify_it() {
    let env = env().await;
    env.users
        .create("admin", "Admin", "correct horse battery", true)
        .await
        .expect("admin");
    let made = env
        .post(
            "/api/v1/admin/users",
            json!({"username": "viewer", "password": "correct horse battery", "email": " Viewer@Example.com "}),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED);
    assert_eq!(made.body["email"], "viewer@example.com");
    assert_eq!(made.body["email_verified"], false);
    let id = made.body["id"].as_str().expect("id").to_string();

    let other = env
        .post(
            "/api/v1/admin/users",
            json!({"username": "other", "password": "correct horse battery"}),
        )
        .await;
    assert!(other.body["email"].is_null());
    assert_eq!(other.body["email_verified"], false);
    let other_id = other.body["id"].as_str().expect("id").to_string();

    let verified = env
        .patch(
            &format!("/api/v1/admin/users/{id}"),
            json!({"email_verified": true}),
        )
        .await;
    assert_eq!(verified.status, StatusCode::OK);
    assert_eq!(verified.body["email_verified"], true);
    assert_eq!(
        env.get(&format!("/api/v1/admin/users/{id}")).await.body["email"],
        "viewer@example.com"
    );

    let taken = env
        .patch(
            &format!("/api/v1/admin/users/{other_id}"),
            json!({"email": "VIEWER@example.com"}),
        )
        .await;
    assert_eq!(taken.status, StatusCode::CONFLICT);
    assert_eq!(error_code(&taken), "email_taken");

    let bad = env
        .patch(
            &format!("/api/v1/admin/users/{other_id}"),
            json!({"email": "nope"}),
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&bad), "invalid_email");
    assert_eq!(bad.body["error"]["details"]["field"], "email");

    let no_email = env
        .patch(
            &format!("/api/v1/admin/users/{other_id}"),
            json!({"email_verified": true}),
        )
        .await;
    assert_eq!(no_email.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&no_email), "invalid_email");

    let changed = env
        .patch(
            &format!("/api/v1/admin/users/{id}"),
            json!({"email": "v2@example.com"}),
        )
        .await;
    assert_eq!(changed.body["email"], "v2@example.com");
    assert_eq!(changed.body["email_verified"], false);

    let cleared = env
        .patch(&format!("/api/v1/admin/users/{id}"), json!({"email": null}))
        .await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert!(cleared.body["email"].is_null());

    // An absent email leaves it alone.
    env.patch(
        &format!("/api/v1/admin/users/{other_id}"),
        json!({"email": "o@example.com"}),
    )
    .await;
    let renamed = env
        .patch(
            &format!("/api/v1/admin/users/{other_id}"),
            json!({"display_name": "Other"}),
        )
        .await;
    assert_eq!(renamed.body["email"], "o@example.com");
}
