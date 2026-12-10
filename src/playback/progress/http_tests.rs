use std::sync::Arc;

use http::HeaderMap;
use serde_json::Value;

use crate::platform::api;

use super::super::items::{CardArt, Summary};
use super::super::testenv::{decode, error_code, request_as, request_full, Env};
use super::super::{Entry, Error, KIND_EPISODE, KIND_MOVIE};
#[tokio::test]
async fn heartbeat_stores_progress() {
    let env = Env::new().await;
    let (status, raw) = env
        .do_request(
            "PUT",
            "/api/v1/items/m1/progress",
            r#"{"position_ms":1000,"duration_ms":10000,"file_id":"f1"}"#,
        )
        .await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode(&raw);
    assert_eq!(got["item_id"], "m1");
    assert_eq!(got["position_ms"], 1000);
    assert_eq!(got["duration_ms"], 10_000);
    assert_eq!(got["watched"], false);
    assert_eq!(got["updated_at"], "1970-01-01T00:00:01Z");

    let (status, raw) = env.do_request("GET", "/api/v1/items/m1/progress", "").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode(&raw)["position_ms"], 1000);
}

#[tokio::test]
async fn heartbeat_watched_rules() {
    let env = Env::new().await;
    for (name, body, watched) in [
        (
            "ninety percent",
            r#"{"position_ms":9000,"duration_ms":10000}"#,
            true,
        ),
        (
            "below ninety percent",
            r#"{"position_ms":8999,"duration_ms":10000}"#,
            false,
        ),
        (
            "explicit true",
            r#"{"position_ms":10,"duration_ms":10000,"watched":true}"#,
            true,
        ),
        (
            "explicit false",
            r#"{"position_ms":9900,"duration_ms":10000,"watched":false}"#,
            false,
        ),
    ] {
        let (status, raw) = env
            .do_request("PUT", "/api/v1/items/m1/progress", body)
            .await;
        assert_eq!(
            status,
            200,
            "{name}: body = {}",
            String::from_utf8_lossy(&raw)
        );
        assert_eq!(decode(&raw)["watched"], watched, "{name}");
    }
}

#[tokio::test]
async fn heartbeat_validation() {
    let env = Env::new().await;
    let cases: [(&str, &str, &str, &str, u16, &str); 9] = [
        (
            "negative position",
            "PUT",
            "/api/v1/items/m1/progress",
            r#"{"position_ms":-1,"duration_ms":10}"#,
            400,
            "invalid_position",
        ),
        (
            "zero duration",
            "PUT",
            "/api/v1/items/m1/progress",
            r#"{"position_ms":0,"duration_ms":0}"#,
            400,
            "invalid_position",
        ),
        (
            "position past duration",
            "PUT",
            "/api/v1/items/m1/progress",
            r#"{"position_ms":11,"duration_ms":10}"#,
            400,
            "invalid_position",
        ),
        (
            "missing fields",
            "PUT",
            "/api/v1/items/m1/progress",
            "{}",
            400,
            "invalid_position",
        ),
        (
            "unknown field",
            "PUT",
            "/api/v1/items/m1/progress",
            r#"{"position_ms":1,"duration_ms":10,"bogus":1}"#,
            400,
            "invalid_json",
        ),
        (
            "unknown item",
            "PUT",
            "/api/v1/items/nope/progress",
            r#"{"position_ms":1,"duration_ms":10}"#,
            404,
            "not_found",
        ),
        (
            "unknown file",
            "PUT",
            "/api/v1/items/m1/progress",
            r#"{"position_ms":1,"duration_ms":10,"file_id":"nope"}"#,
            404,
            "file_not_found",
        ),
        (
            "delete unknown item",
            "DELETE",
            "/api/v1/items/nope/progress",
            "",
            404,
            "not_found",
        ),
        (
            "bad limit",
            "GET",
            "/api/v1/continue-watching?limit=0",
            "",
            400,
            "invalid_limit",
        ),
    ];
    for (name, method, target, body, status, code) in cases {
        let (got_status, raw) = env.do_request(method, target, body).await;
        assert_eq!(
            got_status,
            status,
            "{name}: body = {}",
            String::from_utf8_lossy(&raw)
        );
        assert_eq!(error_code(&raw), code, "{name}");
    }
}

#[tokio::test]
async fn heartbeat_rejects_oversize_body() {
    let env = Env::new().await;
    let body = format!(
        r#"{{"position_ms":1,"duration_ms":10,"file_id":"{}"}}"#,
        "a".repeat(api::MAX_BODY_BYTES + 1)
    );
    let (status, raw) = env
        .do_request("PUT", "/api/v1/items/m1/progress", &body)
        .await;
    assert_eq!(status, 413, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "body_too_large");
}

#[tokio::test]
async fn delete_then_get() {
    let env = Env::new().await;
    let (status, _) = env
        .do_request(
            "PUT",
            "/api/v1/items/m1/progress",
            r#"{"position_ms":1000,"duration_ms":10000}"#,
        )
        .await;
    assert_eq!(status, 200);
    for i in 0..2 {
        let (status, raw) = env
            .do_request("DELETE", "/api/v1/items/m1/progress", "")
            .await;
        assert_eq!(status, 204, "delete {i}: {}", String::from_utf8_lossy(&raw));
    }
    let (status, raw) = env.do_request("GET", "/api/v1/items/m1/progress", "").await;
    assert_eq!(status, 404);
    assert_eq!(error_code(&raw), "no_progress");
}

#[tokio::test]
async fn continue_watching() {
    let env = Env::new().await;
    for id in ["m3", "m1", "m2"] {
        env.upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: KIND_MOVIE.to_string(),
            owner_id: id.to_string(),
            position_ms: 1000,
            duration_ms: 10_000,
            ..Entry::default()
        })
        .await;
    }
    // m3 disappears from the catalog after progress was saved.
    env.items.remove_movie("m3");
    // Watched and zero-position entries are not continue-watching.
    env.upsert(Entry {
        user_id: "local".to_string(),
        owner_kind: KIND_MOVIE.to_string(),
        owner_id: "m2".to_string(),
        position_ms: 9000,
        duration_ms: 10_000,
        watched: true,
        ..Entry::default()
    })
    .await;

    let (status, raw) = env.do_request("GET", "/api/v1/continue-watching", "").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode(&raw);
    let items = got["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["item_id"], "m1");
    assert_eq!(items[0]["kind"], "movie");
    assert_eq!(items[0]["series_id"], Value::Null);
    assert_eq!(items[0]["season_number"], Value::Null);
    assert_eq!(items[0]["episode_number"], Value::Null);
    assert_eq!(items[0]["title"], "First");

    let (status, raw) = env
        .do_request("GET", "/api/v1/continue-watching?limit=1", "")
        .await;
    assert_eq!(status, 200);
    assert_eq!(decode(&raw)["items"].as_array().map(Vec::len), Some(1));

    // An empty list is [], not null.
    let empty = Env::new().await;
    let (_, raw) = empty
        .do_request("GET", "/api/v1/continue-watching", "")
        .await;
    assert_eq!(String::from_utf8_lossy(&raw).trim(), r#"{"items":[]}"#);
}

#[tokio::test]
async fn episode_heartbeat() {
    let env = Env::new().await;
    let (status, raw) = env
        .do_request(
            "PUT",
            "/api/v1/items/e1/progress",
            r#"{"position_ms":2000,"duration_ms":10000,"file_id":"ef1"}"#,
        )
        .await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode(&raw);
    assert_eq!(got["item_id"], "e1");
    assert_eq!(got["position_ms"], 2000);

    let stored = env
        .store
        .get("local", KIND_EPISODE, "e1")
        .await
        .expect("stored");
    assert_eq!(stored.owner_kind, KIND_EPISODE);
    assert_eq!(stored.position_ms, 2000);
    // The same id never writes a movie row.
    let err = env
        .store
        .get("local", KIND_MOVIE, "e1")
        .await
        .expect_err("movie row");
    assert!(matches!(err, Error::NotFound));

    let (status, raw) = env.do_request("GET", "/api/v1/items/e1/progress", "").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode(&raw)["position_ms"], 2000);

    // A file must belong to the resolved item: a movie's file is not an
    // episode's file.
    let (status, raw) = env
        .do_request(
            "PUT",
            "/api/v1/items/e1/progress",
            r#"{"position_ms":1,"duration_ms":10,"file_id":"f1"}"#,
        )
        .await;
    assert_eq!(
        (status, error_code(&raw)),
        (404, "file_not_found".to_string())
    );

    let (status, raw) = env
        .do_request("DELETE", "/api/v1/items/e1/progress", "")
        .await;
    assert_eq!(status, 204, "body = {}", String::from_utf8_lossy(&raw));
    let (status, raw) = env.do_request("GET", "/api/v1/items/e1/progress", "").await;
    assert_eq!((status, error_code(&raw)), (404, "no_progress".to_string()));
}

#[tokio::test]
async fn episode_watched_rule() {
    let env = Env::new().await;
    let (status, raw) = env
        .do_request(
            "PUT",
            "/api/v1/items/e1/progress",
            r#"{"position_ms":9000,"duration_ms":10000}"#,
        )
        .await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(decode(&raw)["watched"], true, "watched at 90%");
}

#[tokio::test]
async fn continue_watching_with_episodes() {
    let env = Env::new().await;
    for (kind, id) in [
        (KIND_EPISODE, "e1"),
        (KIND_MOVIE, "m1"),
        (KIND_EPISODE, "e2"),
        (KIND_EPISODE, "gone"),
    ] {
        env.upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: kind.to_string(),
            owner_id: id.to_string(),
            position_ms: 1000,
            duration_ms: 10_000,
            ..Entry::default()
        })
        .await;
    }
    // Deleted from the catalog after progress.
    env.items.remove_episode("gone");
    // The movie has card art; the episodes have none.
    if let Some(m1) = env.items.movies.lock().expect("movies").get_mut("m1") {
        m1.library_id = "lib-movies".to_string();
        m1.genres = vec!["Drama".to_string()];
        m1.tagline = "A Los Angeles crime saga.".to_string();
        m1.overview = "A thief and a detective.".to_string();
    }
    // The episode carries its series' text; this series has no tagline.
    if let Some(e2) = env.items.episodes.lock().expect("episodes").get_mut("e2") {
        e2.overview = "A town with a secret.".to_string();
    }
    env.items.art.lock().expect("art").insert(
        "m1".to_string(),
        CardArt {
            poster_url: "/images/movies/m1/poster".to_string(),
            logo_url: "/images/movies/m1/logo".to_string(),
            ..CardArt::default()
        },
    );

    let (status, raw) = env.do_request("GET", "/api/v1/continue-watching", "").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode(&raw);
    let items = got["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "{items:?}");
    // Newest first; the vanished episode and older episode of the same show are
    // skipped.
    for (index, want) in ["e2", "m1"].iter().enumerate() {
        assert_eq!(items[index]["item_id"], *want, "items[{index}]");
    }
    assert_eq!(items[0]["title"], "The Show");
    assert_eq!(items[0]["year"], 2010);
    assert_eq!(items[0]["kind"], "episode");
    assert_eq!(items[0]["series_id"], "s1");
    assert_eq!(items[0]["season_number"], 1);
    assert_eq!(items[0]["episode_number"], 2);
    assert_eq!(items[1]["kind"], "movie");
    assert_eq!(items[1]["series_id"], Value::Null);
    // The card fields are always there; an image the item lacks is left out.
    assert_eq!(items[0]["genres"], serde_json::json!([]));
    assert!(items[0].get("library_id").is_some());
    for url in ["poster_url", "still_url", "backdrop_url", "logo_url"] {
        assert!(items[0].get(url).is_none(), "{url} without an image");
    }
    assert_eq!(items[1]["library_id"], "lib-movies");
    assert_eq!(items[1]["genres"], serde_json::json!(["Drama"]));
    assert_eq!(items[1]["poster_url"], "/images/movies/m1/poster");
    assert_eq!(items[1]["logo_url"], "/images/movies/m1/logo");
    assert!(items[1].get("backdrop_url").is_none());
    assert!(items[1].get("still_url").is_none());
    // The hero text: present when set, left out when empty.
    assert_eq!(items[1]["tagline"], "A Los Angeles crime saga.");
    assert_eq!(items[1]["overview"], "A thief and a detective.");
    assert_eq!(items[0]["overview"], "A town with a secret.");
    assert!(
        items[0].get("tagline").is_none(),
        "empty tagline is left out"
    );
    // Art is read once, for the kept items only: not for e1, which the row
    // drops behind e2 of the same show, nor for the vanished episode.
    assert_eq!(
        *env.items.art_reads.lock().expect("art reads"),
        vec![vec!["e2".to_string(), "m1".to_string()]]
    );
    assert_eq!(items[0]["next_episode"], Value::Null);
    assert_eq!(items[1]["next_episode"], Value::Null);
    assert!(
        String::from_utf8_lossy(&raw).contains(r#""next_episode":null"#),
        "movie next_episode must encode as null"
    );
}

#[tokio::test]
async fn continue_watching_reads_art_only_for_kept_items() {
    // A binge: forty watched-into episodes of one show. The row keeps the
    // newest one, and only that one has its art read.
    let env = Env::new().await;
    for number in 1..=40 {
        let id = format!("binge-{number}");
        env.items.add_episode(Summary {
            id: id.clone(),
            series_id: "binge".to_string(),
            title: "The Binge".to_string(),
            episode_number: number,
            ..Summary::default()
        });
        env.upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: KIND_EPISODE.to_string(),
            owner_id: id,
            position_ms: 1000,
            duration_ms: 10_000,
            ..Entry::default()
        })
        .await;
    }

    let (status, raw) = env.do_request("GET", "/api/v1/continue-watching", "").await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode(&raw);
    let items = got["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["item_id"], "binge-40");
    assert_eq!(
        *env.items.art_reads.lock().expect("art reads"),
        vec![vec!["binge-40".to_string()]]
    );
}

#[tokio::test]
async fn continue_watching_groups_series_before_limit() {
    let env = Env::new().await;
    env.items.add_episode(Summary {
        id: "other".to_string(),
        series_id: "s2".to_string(),
        title: "The Show".to_string(),
        year: 2010,
        ..Default::default()
    });
    for id in ["other", "e2", "e1"] {
        env.upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: KIND_EPISODE.to_string(),
            owner_id: id.to_string(),
            position_ms: 1000,
            duration_ms: 10_000,
            ..Entry::default()
        })
        .await;
    }
    let (status, raw) = env
        .do_request("GET", "/api/v1/continue-watching?limit=2", "")
        .await;
    assert_eq!(status, 200, "body = {}", String::from_utf8_lossy(&raw));
    let got = decode(&raw);
    let items = got["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(items[0]["item_id"], "e1");
    assert_eq!(items[1]["item_id"], "other");
    assert_eq!(items[0]["next_episode"]["id"], "e2");
}

#[tokio::test]
async fn continue_watching_malformed_query() {
    let env = Env::new().await;
    let (status, raw) = env
        .do_request("GET", "/api/v1/continue-watching?%zz", "")
        .await;
    assert_eq!(status, 400, "body = {}", String::from_utf8_lossy(&raw));
    assert_eq!(error_code(&raw), "invalid_query_string");
}

#[tokio::test]
async fn resume_lookup() {
    let env = Env::new().await;
    let lookup = super::super::resume::ResumeLookup::new(Arc::clone(&env.store));

    use crate::playback::start::Progress as _;
    let (ms, ok) = lookup.resume_position("local", KIND_MOVIE, "m1").await;
    assert_eq!((ms, ok), (0, false), "missing");

    env.store
        .upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: KIND_MOVIE.to_string(),
            owner_id: "m1".to_string(),
            position_ms: 1234,
            duration_ms: 10_000,
            ..Entry::default()
        })
        .await
        .expect("upsert");
    let (ms, ok) = lookup.resume_position("local", KIND_MOVIE, "m1").await;
    assert_eq!((ms, ok), (1234, true), "resume");

    env.store
        .upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: KIND_MOVIE.to_string(),
            owner_id: "m1".to_string(),
            position_ms: 1234,
            duration_ms: 10_000,
            watched: true,
            ..Entry::default()
        })
        .await
        .expect("upsert");
    let (ms, ok) = lookup.resume_position("local", KIND_MOVIE, "m1").await;
    assert_eq!((ms, ok), (0, false), "watched");

    env.store
        .upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: KIND_MOVIE.to_string(),
            owner_id: "m1".to_string(),
            position_ms: 0,
            duration_ms: 10_000,
            ..Entry::default()
        })
        .await
        .expect("upsert");
    let (ms, ok) = lookup.resume_position("local", KIND_MOVIE, "m1").await;
    assert_eq!((ms, ok), (0, false), "zero position");

    // Progress is keyed by owner kind: an episode id never reads a movie row.
    env.store
        .upsert(Entry {
            user_id: "local".to_string(),
            owner_kind: KIND_EPISODE.to_string(),
            owner_id: "e1".to_string(),
            position_ms: 4321,
            duration_ms: 10_000,
            ..Entry::default()
        })
        .await
        .expect("upsert");
    let (ms, ok) = lookup.resume_position("local", KIND_EPISODE, "e1").await;
    assert_eq!((ms, ok), (4321, true), "episode resume");
    let (ms, ok) = lookup.resume_position("local", KIND_MOVIE, "e1").await;
    assert_eq!((ms, ok), (0, false), "movie lookup of an episode");
}

/// `KIND_EPISODE`/`KIND_MOVIE` are used by the series tests too.
#[allow(dead_code)]
fn kinds() -> (&'static str, &'static str) {
    (KIND_MOVIE, KIND_EPISODE)
}

#[tokio::test]
async fn a_late_save_does_not_replace_a_newer_one_from_the_same_player() {
    let env = Env::new().await;
    // (name, position, player, stored position after it)
    for (name, position, player, stored) in [
        ("first", 2000, r#","player":{"id":"a","seq":2}"#, 2000),
        ("late", 4000, r#","player":{"id":"a","seq":1}"#, 2000),
        ("repeated", 4000, r#","player":{"id":"a","seq":2}"#, 2000),
        (
            "newer, seeked back",
            1000,
            r#","player":{"id":"a","seq":3}"#,
            1000,
        ),
        (
            "another player",
            5000,
            r#","player":{"id":"b","seq":1}"#,
            5000,
        ),
        ("no order", 6000, "", 6000),
        (
            "after no order",
            3000,
            r#","player":{"id":"b","seq":2}"#,
            3000,
        ),
    ] {
        let body = format!(r#"{{"position_ms":{position},"duration_ms":10000{player}}}"#);
        let (status, raw) = env
            .do_request("PUT", "/api/v1/items/m1/progress", &body)
            .await;
        assert_eq!(status, 200, "{name}");
        assert_eq!(decode(&raw)["position_ms"], stored, "{name}: answer");
        let (_, raw) = env.do_request("GET", "/api/v1/items/m1/progress", "").await;
        assert_eq!(decode(&raw)["position_ms"], stored, "{name}: stored");
    }
}

#[tokio::test]
async fn a_save_with_half_an_order_or_a_bad_player_id_is_rejected() {
    let env = Env::new().await;
    let long = format!(r#"{{"id":"{}","seq":1}}"#, "a".repeat(65));
    for player in [
        r#"{"id":"a"}"#,
        r#"{"seq":1}"#,
        r#"{"id":"","seq":1}"#,
        &long,
    ] {
        let body = format!(r#"{{"position_ms":1,"duration_ms":10,"player":{player}}}"#);
        let (status, raw) = env
            .do_request("PUT", "/api/v1/items/m1/progress", &body)
            .await;
        assert_eq!(status, 400, "{player}");
        assert_eq!(error_code(&raw), "invalid_json", "{player}");
    }
}

/// The sign-in comes before the parameter and the body, and the body before the
/// item.
#[tokio::test]
async fn the_checks_run_in_order() {
    let env = Env::new().await;
    let good = r#"{"position_ms":1,"duration_ms":10}"#;
    for (method, id, body, user, status, code) in [
        ("PUT", "%ff", "{", "", 401, "unauthenticated"),
        ("PUT", "nope", "{", "", 401, "unauthenticated"),
        ("DELETE", "nope", "", "", 401, "unauthenticated"),
        ("GET", "nope", "", "", 401, "unauthenticated"),
        ("PUT", "%ff", "{", "local", 404, "not_found"),
        ("DELETE", "%ff", "", "local", 404, "not_found"),
        ("GET", "%ff", "", "local", 404, "not_found"),
        ("PUT", "nope", "{", "local", 400, "invalid_json"),
        ("PUT", "nope", "", "local", 400, "invalid_json"),
        ("PUT", "nope", "{}", "local", 400, "invalid_position"),
        ("PUT", "nope", good, "local", 404, "not_found"),
        ("POST", "m1", good, "local", 404, "not_found"),
    ] {
        let target = format!("/api/v1/items/{id}/progress");
        let headers = HeaderMap::new();
        let (got, raw) = request_as(&env.router, method, &target, body, &headers, user).await;
        let name = format!("{method} {id} {body:?} as {user:?}");
        assert_eq!((got, error_code(&raw).as_str()), (status, code), "{name}");
    }
}

#[tokio::test]
async fn a_heartbeat_not_sent_as_json_is_refused() {
    // A browser sends a text body to another site without asking it first,
    // so only a JSON body can be trusted to come from moss's own pages.
    let env = Env::new().await;
    let mut headers = HeaderMap::new();
    headers.insert("content-type", "text/plain".parse().expect("header"));
    let body = r#"{"position_ms":1,"duration_ms":10}"#;
    let target = "/api/v1/items/m1/progress";
    let (status, raw) = request_as(&env.router, "PUT", target, body, &headers, "local").await;
    assert_eq!(
        (status, error_code(&raw).as_str()),
        (415, "unsupported_media_type")
    );
}

#[tokio::test]
async fn unchanged_progress_is_not_sent_again() {
    let env = Env::new().await;
    let item = "/api/v1/items/m1/progress";
    let save = |position: i64| format!(r#"{{"position_ms":{position},"duration_ms":10000}}"#);
    env.do_request("PUT", item, &save(1000)).await;
    let get = |target: &'static str, headers: HeaderMap| {
        let router = env.router.clone();
        async move { request_full(&router, "GET", target, "", &headers, "local").await }
    };
    for (position, target) in [(2000, item), (3000, "/api/v1/continue-watching")] {
        let (status, headers, _) = get(target, HeaderMap::new()).await;
        assert_eq!(status, 200, "{target}");
        let mut known = HeaderMap::new();
        known.insert("if-none-match", headers["etag"].clone());
        let (status, _, raw) = get(target, known.clone()).await;
        assert_eq!((status, raw.len()), (304, 0), "{target}");
        env.do_request("PUT", item, &save(position)).await;
        let (status, _, _) = get(target, known).await;
        assert_eq!(status, 200, "{target}: changed");
    }
}
