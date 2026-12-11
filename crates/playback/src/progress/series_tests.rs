//! The series-progress tests, ported from
//! `internal/playback/progress/series_test.go`.

use http::HeaderMap;

use crate::progress::testenv::{request_full, Env};
use crate::progress::{Entry, KIND_EPISODE};

async fn series_env() -> Env {
    let env = Env::new().await;
    env.items.set_series("s1", vec!["e1", "e2", "e3"]);
    env.items.set_series("s2", Vec::new());
    env
}

#[tokio::test]
async fn series_progress_revision() {
    let env = series_env().await;
    let get = |user: &'static str, tag: Option<String>| {
        let router = env.router.clone();
        async move {
            let mut headers = HeaderMap::new();
            if let Some(tag) = tag {
                headers.insert("if-none-match", tag.parse().expect("header"));
            }
            let (status, response_headers, body) = request_full(
                &router,
                "GET",
                "/api/v1/series/s1/progress",
                "",
                &headers,
                user,
            )
            .await;
            let tag = response_headers
                .get("etag")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string();
            (status, tag, body)
        }
    };

    let (status, tag, _) = get("local", None).await;
    assert_eq!(status, 200);
    assert!(!tag.is_empty(), "no ETag");

    let (status, _, body) = get("local", Some(tag.clone())).await;
    assert_eq!(status, 304, "unchanged: {}", String::from_utf8_lossy(&body));
    assert!(body.is_empty());

    let (status, _, _) = get("other", Some(tag.clone())).await;
    assert_eq!(status, 200, "another user must not share the tag");

    env.store
        .upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: KIND_EPISODE.to_string(),
            owner_id: "e1".to_string(),
            position_ms: 20,
            duration_ms: 100,
            ..Entry::default()
        })
        .await
        .expect("upsert");
    let (status, updated_tag, body) = get("local", Some(tag)).await;
    assert_eq!(status, 200, "updated: {}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains(r#""position_ms":20"#));

    env.store
        .delete("local", KIND_EPISODE, "e1")
        .await
        .expect("delete");
    let (status, deleted_tag, body) = get("local", Some(updated_tag)).await;
    assert_eq!(status, 200, "deleted: {}", String::from_utf8_lossy(&body));
    assert!(!String::from_utf8_lossy(&body).contains(r#""position_ms":20"#));

    env.items.set_series("s1", vec!["e2", "e1"]);
    let (status, _, _) = get("local", Some(deleted_tag)).await;
    assert_eq!(status, 200, "reordered episodes must change the tag");
}
