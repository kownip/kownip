//! The series-progress tests, ported from
//! `internal/playback/progress/series_test.go`.

use std::sync::Arc;

use async_trait::async_trait;
use http::HeaderMap;

use crate::playback::progress::http::{Handler, OwnerLibraries};
use crate::playback::progress::testenv::{decode, error_code, request_full, router_for, Env};
use crate::playback::progress::{Entry, KIND_EPISODE};
use moss_platform::identity;

fn watched_set(ids: &[&str]) -> impl Fn(&str) -> bool {
    let ids: Vec<String> = ids.iter().map(|id| (*id).to_string()).collect();
    move |id: &str| ids.iter().any(|known| known == id)
}

#[test]
fn next_episode_id() {
    let episodes: Vec<String> = ["e1", "e2", "e3", "e4"]
        .iter()
        .map(|id| (*id).to_string())
        .collect();
    let cases: [(&str, &[&str], &str); 6] = [
        ("nothing watched starts at the first episode", &[], "e1"),
        ("after the last watched episode", &["e1", "e2"], "e3"),
        (
            "a watched episode in the middle does not hide the ones after it",
            &["e2"],
            "e3",
        ),
        (
            "skipped episodes after the last watched one come next",
            &["e1", "e4"],
            "e2",
        ),
        (
            "when nothing follows, the first unwatched episode",
            &["e2", "e3", "e4"],
            "e1",
        ),
        (
            "every episode watched has no next",
            &["e1", "e2", "e3", "e4"],
            "",
        ),
    ];
    for (name, watched, want) in cases {
        assert_eq!(
            super::next_episode_id(&episodes, watched_set(watched)),
            want,
            "{name}"
        );
    }
    assert_eq!(super::next_episode_id(&[], watched_set(&[])), "");
}

async fn series_env() -> Env {
    let env = Env::new().await;
    env.items.set_series("s1", vec!["e1", "e2", "e3"]);
    env.items.set_series("s2", Vec::new());
    env
}

#[tokio::test]
async fn series_progress_lists_progress_in_order_and_next_episode() {
    let env = series_env().await;
    for (id, position, duration, watched) in [("e1", 1000, 1000, true), ("e2", 300, 1000, false)] {
        env.store
            .upsert(Entry {
                user_id: "local".to_string(),
                owner_kind: KIND_EPISODE.to_string(),
                owner_id: id.to_string(),
                position_ms: position,
                duration_ms: duration,
                watched,
                ..Entry::default()
            })
            .await
            .expect("upsert");
    }

    let (status, raw) = env
        .do_request("GET", "/api/v1/series/s1/progress", "")
        .await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let body = decode(&raw);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(items[0]["episode_id"], "e1");
    assert_eq!(items[0]["watched"], true);
    assert_eq!(items[0]["duration_ms"], 1000);
    assert_eq!(items[1]["episode_id"], "e2");
    assert_eq!(items[1]["watched"], false);
    assert_eq!(items[1]["position_ms"], 300);
    // The partly watched episode follows the last watched one.
    assert_eq!(body["next_episode_id"], "e2");
}

#[tokio::test]
async fn series_progress_next_episode_cases() {
    let env = series_env().await;
    let body = decode(
        &env.do_request("GET", "/api/v1/series/s1/progress", "")
            .await
            .1,
    );
    assert_eq!(body["next_episode_id"], "e1", "nothing watched");
    assert_eq!(body["items"].as_array().map(Vec::len), Some(0));

    let env = series_env().await;
    env.store
        .upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: KIND_EPISODE.to_string(),
            owner_id: "e1".to_string(),
            position_ms: 1000,
            duration_ms: 1000,
            watched: true,
            ..Entry::default()
        })
        .await
        .expect("upsert");
    let body = decode(
        &env.do_request("GET", "/api/v1/series/s1/progress", "")
            .await
            .1,
    );
    assert_eq!(
        body["next_episode_id"], "e2",
        "after the last watched episode"
    );

    let env = series_env().await;
    for id in ["e1", "e2", "e3"] {
        env.store
            .upsert(Entry {
                user_id: "local".to_string(),
                owner_kind: KIND_EPISODE.to_string(),
                owner_id: id.to_string(),
                position_ms: 1000,
                duration_ms: 1000,
                watched: true,
                ..Entry::default()
            })
            .await
            .expect("upsert");
    }
    let (status, raw) = env
        .do_request("GET", "/api/v1/series/s1/progress", "")
        .await;
    assert_eq!(status, 200);
    assert!(
        !String::from_utf8_lossy(&raw).contains("next_episode_id"),
        "every episode watched must leave the key out"
    );
}

#[tokio::test]
async fn series_progress_empty_series_and_missing() {
    let env = series_env().await;
    let (status, raw) = env
        .do_request("GET", "/api/v1/series/s2/progress", "")
        .await;
    let text = String::from_utf8_lossy(&raw);
    assert_eq!(status, 200, "{text}");
    assert!(text.contains(r#""items":[]"#), "{text}");
    assert!(!text.contains("next_episode_id"), "{text}");

    let (status, raw) = env
        .do_request("GET", "/api/v1/series/nope/progress", "")
        .await;
    assert_eq!((status, error_code(&raw)), (404, "not_found".to_string()));
}

/// Sees the libraries listed.
struct FixedAccess {
    libraries: Vec<String>,
}

#[async_trait]
impl identity::Access for FixedAccess {
    async fn libraries(&self, _user_id: &str) -> Result<Vec<String>, identity::Error> {
        Ok(self.libraries.clone())
    }
}

/// Places each series in a library.
struct SeriesLibraries(std::collections::BTreeMap<String, String>);

#[async_trait]
impl OwnerLibraries for SeriesLibraries {
    async fn owner_library_id(
        &self,
        owner_kind: &str,
        owner_id: &str,
    ) -> moss_catalog::Result<String> {
        match self.0.get(owner_id) {
            Some(library) if owner_kind == moss_catalog::OWNER_SERIES => Ok(library.clone()),
            _ => Err(moss_catalog::Error::NotFound),
        }
    }
}

#[tokio::test]
async fn series_progress_respects_library_access() {
    let env = series_env().await;
    let mut owners = std::collections::BTreeMap::new();
    owners.insert("s1".to_string(), "lib-a".to_string());
    let handler = Arc::new(
        Handler::new(
            Arc::clone(&env.store),
            Arc::clone(&env.items) as Arc<dyn crate::playback::progress::items::Items>,
        )
        .with_access(
            Arc::new(FixedAccess {
                libraries: vec!["lib-b".to_string()],
            }),
            Arc::new(SeriesLibraries(owners)),
        ),
    );
    let router = router_for(handler);
    let (status, raw) = crate::playback::progress::testenv::request(
        &router,
        "GET",
        "/api/v1/series/s1/progress",
        "",
        &HeaderMap::new(),
    )
    .await;
    assert_eq!((status, error_code(&raw)), (404, "not_found".to_string()));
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

#[test]
fn pick_next_episode_skips_episodes_without_a_file() {
    let episodes: Vec<String> = ["e1", "e2", "e3", "e4"].map(String::from).to_vec();
    let has_file = |id: &str| id == "e1" || id == "e4";
    let pick =
        |watched: &[&str]| super::pick_next_episode(&episodes, watched_set(watched), has_file);

    // After e1 the files-only pick is e4; e2 and e3 are named as passed over.
    assert_eq!(
        pick(&["e1"]),
        ("e4".to_string(), vec!["e2".into(), "e3".into()])
    );
    // Nothing watched: e1 itself.
    assert_eq!(pick(&[]), ("e1".to_string(), Vec::new()));
    // Everything with a file is watched: no pick, the first missing one after
    // the last watched episode.
    assert_eq!(pick(&["e1", "e4"]), (String::new(), Vec::new()));
    assert_eq!(pick(&["e1", "e2"]), ("e4".to_string(), vec!["e3".into()]));
    // The last watched episode is e1 and the only unwatched file is behind it.
    let only_missing = super::pick_next_episode(&episodes, watched_set(&["e1"]), |id| id == "e1");
    assert_eq!(only_missing, (String::new(), vec!["e2".to_string()]));
}
