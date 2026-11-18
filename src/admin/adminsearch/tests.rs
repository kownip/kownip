//! The admin search's behaviour: the six kinds, their order, the filters and
//! the errors. Go has no package tests for `internal/admin/adminsearch` (the
//! server's `TestAdminSearch` pins its route), so these cover what that test
//! does not: files, roles, jobs, limits and the path helpers.

use std::sync::Arc;

use axum::body::Body;
use http::Method;
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::*;
use crate::platform::api;
use crate::platform::registry;

fn entry(kind: &str, name: &str, label: &str, description: &str, page: &str) -> registry::Entry {
    registry::Entry {
        kind: kind.to_string(),
        name: name.to_string(),
        label: label.to_string(),
        description: description.to_string(),
        page: page.to_string(),
    }
}

fn sources() -> Sources {
    Sources {
        settings: vec![entry(
            "setting",
            "admin.settings.transcode.max_concurrent",
            "Concurrent transcodes",
            "Transcodes that may run at once.",
            "transcode",
        )],
        pages: pages(),
        files: Some(Arc::new(|query: &str, limit: i64| {
            let query = query.to_string();
            Box::pin(async move {
                let all = [
                    File {
                        id: "f1".to_string(),
                        library_id: "l1".to_string(),
                        library_name: "Films".to_string(),
                        path: "Batman (1989).mp4".to_string(),
                        owner_kind: "movie".to_string(),
                        owner_id: "m1".to_string(),
                        removed: false,
                    },
                    File {
                        id: "f2".to_string(),
                        library_id: "l1".to_string(),
                        library_name: "Films".to_string(),
                        path: "Batman Returns (1992).mp4".to_string(),
                        owner_kind: "movie".to_string(),
                        owner_id: "m2".to_string(),
                        removed: true,
                    },
                ];
                let query = query.to_lowercase();
                Ok(all
                    .into_iter()
                    .filter(|f| f.path.to_lowercase().contains(&query))
                    .take(limit.max(0) as usize)
                    .collect())
            }) as BoxFuture<'_, Result<Vec<File>, String>>
        })),
        users: Some(Arc::new(|| {
            Box::pin(async {
                Ok(vec![
                    User {
                        id: "u1".to_string(),
                        username: "carol".to_string(),
                        display_name: "Carol Danvers".to_string(),
                        is_admin: true,
                        disabled: false,
                    },
                    User {
                        id: "u2".to_string(),
                        username: "bob".to_string(),
                        display_name: String::new(),
                        is_admin: false,
                        disabled: true,
                    },
                ]) as Result<Vec<User>, String>
            }) as BoxFuture<'static, Result<Vec<User>, String>>
        })),
        roles: Some(Arc::new(|| {
            Box::pin(async {
                Ok(vec![
                    Role {
                        id: "r1".to_string(),
                        name: "Carers".to_string(),
                    },
                    Role {
                        id: "r2".to_string(),
                        name: "Viewers".to_string(),
                    },
                ]) as Result<Vec<Role>, String>
            }) as BoxFuture<'static, Result<Vec<Role>, String>>
        })),
        jobs: Some(Arc::new(|| {
            vec![
                Job {
                    id: "j1".to_string(),
                    kind: "scan".to_string(),
                    key: "l1".to_string(),
                    state: "running".to_string(),
                    created_at: Timestamp(1),
                },
                Job {
                    id: "j2".to_string(),
                    kind: "reindex".to_string(),
                    key: "search".to_string(),
                    state: "completed".to_string(),
                    created_at: Timestamp(2),
                },
            ]
        })),
        library_name: Some(Arc::new(|id: &str| {
            Box::pin(async move {
                if id == "l1" {
                    "Films".to_string()
                } else {
                    String::new()
                }
            }) as BoxFuture<'_, String>
        })),
    }
}

fn router(src: Sources) -> axum::routing::Router {
    let handler = Arc::new(Handler::new(src));
    let mut mux = api::Mux::new();
    handler.routes(&mut mux);
    crate::catalog::tests::with_users(mux.router())
}

struct Reply {
    status: u16,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }

    fn items(&self) -> Vec<serde_json::Value> {
        self.json()["items"].as_array().cloned().unwrap_or_default()
    }

    fn ids(&self) -> Vec<String> {
        self.items()
            .iter()
            .map(|h| h["id"].as_str().unwrap_or_default().to_string())
            .collect()
    }
}

async fn get(router: axum::routing::Router, target: &str) -> Reply {
    let request = http::Request::builder()
        .method(Method::GET)
        .uri(target)
        .header("X-User", "root")
        .header("X-Admin", "1")
        .body(Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    Reply {
        status: response.status().as_u16(),
        body: response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec(),
    }
}

#[tokio::test]
async fn kinds_come_grouped_in_order() {
    let reply = get(router(sources()), "/api/v1/admin/search?q=car&limit=50").await;
    assert_eq!(reply.status, 200, "admin search = {}", reply.json());
    // "car": page (none), setting (none), user carol, role Carers.
    assert_eq!(
        reply.ids(),
        vec!["u1".to_string(), "r1".to_string()],
        "car = {}",
        reply.json()
    );
    let items = reply.items();
    assert_eq!(items[0]["kind"], "user");
    assert_eq!(items[0]["title"], "carol");
    assert_eq!(items[0]["subtitle"], "Carol Danvers · Administrator · User");
    assert_eq!(items[1]["kind"], "role");
    assert_eq!(items[1]["subtitle"], "Role");

    // A user's subtitle names the flags it has, and nothing else.
    let reply = get(router(sources()), "/api/v1/admin/search?q=bob&kind=user").await;
    let items = reply.items();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["subtitle"], "Disabled · User");
}

#[tokio::test]
async fn files_roles_and_jobs_are_found() {
    let reply = get(router(sources()), "/api/v1/admin/search?q=batman&kind=file").await;
    let items = reply.items();
    assert_eq!(items.len(), 2, "batman = {}", reply.json());
    assert_eq!(items[0]["kind"], "file");
    assert_eq!(items[0]["title"], "Batman (1989).mp4");
    assert_eq!(items[0]["subtitle"], "Films · .");
    assert_eq!(items[1]["subtitle"], "Films · . · Removed");
    assert_eq!(items[0]["matched"], "path");

    // A job's key becomes the library's name when it has one.
    let reply = get(router(sources()), "/api/v1/admin/search?q=scan&kind=job").await;
    let items = reply.items();
    assert_eq!(items.len(), 1, "scan = {}", reply.json());
    assert_eq!(items[0]["title"], "Scan · Films");
    assert_eq!(items[0]["subtitle"], "Job · running");
    // Newest first.
    let reply = get(router(sources()), "/api/v1/admin/search?q=eindex&kind=job").await;
    let items = reply.items();
    assert_eq!(items[0]["id"], "j2", "reindex = {}", reply.json());
}

#[tokio::test]
async fn unknown_kinds_match_nothing_and_limits_apply() {
    let reply = get(
        router(sources()),
        "/api/v1/admin/search?q=batman&kind=person",
    )
    .await;
    assert!(reply.items().is_empty(), "unknown kind = {}", reply.json());
    // The limit is per kind.
    let reply = get(
        router(sources()),
        "/api/v1/admin/search?q=batman&kind=file&limit=1",
    )
    .await;
    assert_eq!(reply.items().len(), 1, "limit = {}", reply.json());
}

#[tokio::test]
async fn bad_requests_are_refused() {
    for (target, code) in [
        ("/api/v1/admin/search", "invalid_query"),
        ("/api/v1/admin/search?q=%20", "invalid_query"),
        ("/api/v1/admin/search?q=a&limit=0", "invalid_limit"),
        ("/api/v1/admin/search?q=a&limit=51", "invalid_limit"),
        ("/api/v1/admin/search?q=a&limit=x", "invalid_limit"),
        ("/api/v1/admin/search?q=a&kind=%%%", "invalid_query_string"),
    ] {
        let reply = get(router(sources()), target).await;
        assert_eq!(reply.status, 400, "GET {target} = {}", reply.json());
        assert_eq!(
            reply.json()["error"]["code"].as_str().unwrap_or_default(),
            code,
            "GET {target}"
        );
    }
    let long = format!("/api/v1/admin/search?q={}", "a".repeat(201));
    assert_eq!(
        get(router(sources()), &long).await.status,
        400,
        "long query"
    );
}

#[test]
fn path_helpers_match_go() {
    assert_eq!(path_base("Batman (1989).mp4"), "Batman (1989).mp4");
    assert_eq!(path_base("Films/Batman (1989).mp4"), "Batman (1989).mp4");
    assert_eq!(path_base("Films/"), "Films");
    assert_eq!(path_base("/"), "/");
    assert_eq!(path_base(""), ".");
    assert_eq!(path_dir("Batman (1989).mp4"), ".");
    assert_eq!(path_dir("Films/Batman (1989).mp4"), "Films");
    assert_eq!(path_dir("/Batman.mp4"), "/");
    assert_eq!(path_dir("a//b/Movie.mkv"), "a/b");
    assert_eq!(path_dir("a/./Movie.mkv"), "a");
    assert_eq!(path_dir("a/b/../Movie.mkv"), "a");
    assert_eq!(path_dir(""), ".");
}
