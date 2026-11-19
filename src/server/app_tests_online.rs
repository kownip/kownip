//! `TestOnlineSearchPolicy` from `internal/server/search_test.go`: the admin
//! config route changes the running online-search policy.

use http::Method;
use serde_json::{json, Value};

use super::app_tests::{new_env_with, num_at, str_at};

/// A TMDB stand-in answering every search with one result.
async fn tmdb_stub() -> String {
    use axum::routing::get;
    use axum::Json;

    let app = axum::Router::new()
        .route(
            "/search/movie",
            get(|| async {
                Json(json!({"results": [{
                    "id": 1, "title": "A Film", "original_title": "A Film",
                    "original_language": "en", "release_date": "2020-01-01",
                    "overview": "overview", "popularity": 1.0, "poster_path": "",
                }]}))
            }),
        )
        .route(
            "/search/tv",
            get(|| async {
                Json(json!({"results": [{
                    "id": 2, "name": "A Show", "original_name": "A Show",
                    "original_language": "en", "first_air_date": "2020-01-01",
                    "overview": "overview", "popularity": 1.0, "poster_path": "",
                }]}))
            }),
        )
        .route("/configuration", get(|| async {
            Json(json!({"images": {"secure_base_url": "http://127.0.0.1/", "poster_sizes": ["w185"], "backdrop_sizes": ["w780"], "still_sizes": ["w300"]}}))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stub");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

/// `TestOnlineSearchPolicy`.
#[tokio::test]
async fn online_search_policy() {
    let base = tmdb_stub().await;
    let mut env = new_env_with(|cfg| {
        cfg.tmdb_api_key = crate::platform::secrets::Secret::new("stub-key");
        cfg.tmdb_base_url = base;
    })
    .await;
    let user = env.sign_in("bob", false).await;

    // The per-user limit counts provider requests, not cached answers.
    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"admin.settings.search.online_per_minute": 2})),
        )
        .await;
    assert_eq!(status, 200, "set limit: {body}");

    for q in ["batman", "amelie", "batman"] {
        let (status, body, _) = env
            .call_with(
                Some(&user),
                Method::GET,
                &format!("/api/v1/search/online?q={q}"),
                None,
            )
            .await;
        assert_eq!(status, 200, "online {q}: {body}");
    }
    let (status, body, headers) = env
        .call_with(
            Some(&user),
            Method::GET,
            "/api/v1/search/online?q=heat",
            None,
        )
        .await;
    assert_eq!(status, 429, "over the limit: {body}");
    assert_eq!(str_at(&body, &["error", "code"]), "rate_limited");
    assert!(
        headers
            .get(http::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| !v.is_empty()),
        "no Retry-After"
    );

    // Turning online search off for users leaves administrators allowed.
    let (status, _, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_SEARCH_ONLINE_FOR_USERS": "false"})),
        )
        .await;
    assert_eq!(status, 200, "disable online search");
    let (status, body, _) = env
        .call_with(
            Some(&user),
            Method::GET,
            "/api/v1/search/online?q=dune",
            None,
        )
        .await;
    assert_eq!(status, 403, "disabled for users: {body}");
    assert_eq!(str_at(&body, &["error", "code"]), "online_search_disabled");
    let (status, _, _) = env
        .call(Method::GET, "/api/v1/search/online?q=dune", None)
        .await;
    assert_eq!(status, 200, "the administrator while disabled");

    // The settings list shows the search settings by name.
    let (_, cfg, _) = env.call(Method::GET, "/api/v1/admin/config", None).await;
    let found = cfg["items"]
        .as_array()
        .map(|items| {
            items.iter().any(|item| {
                item["name"] == json!("admin.settings.search.online_for_users")
                    && item["value"] == json!("false")
                    && item["page"] == json!("search")
                    && item["label"]
                        .as_str()
                        .is_some_and(|label| !label.is_empty())
            })
        })
        .unwrap_or(false);
    assert!(
        found,
        "admin config lacks the online search setting by name"
    );
    let _ = num_at(&cfg, &["items"]);
}

/// Keeps the `Value` import honest for the stub's JSON literals.
#[allow(dead_code)]
fn keep(value: Value) -> Value {
    value
}
