//! The warm routes: the file each item warms, the switches, coalescing, the
//! rate limit and visibility, and `GET /fast-start`.

use async_trait::async_trait;
use http::HeaderMap;

use super::*;
use crate::acquisition::fast_start_http::Handler;
use crate::download::fast_start::DEFAULT_HOVER_DWELL_MS;
use crate::platform::identity;
use crate::playback::progress::testenv::request_full;

/// Sees the libraries listed.
struct FixedAccess(Vec<String>);

#[async_trait]
impl identity::Access for FixedAccess {
    async fn libraries(&self, _user_id: &str) -> Result<Vec<String>, identity::Error> {
        Ok(self.0.clone())
    }
}

struct Routes {
    router: axum::routing::Router,
    scheduler: Arc<Scheduler>,
}

fn routes(e: &Env, fast: &Arc<FastStart>) -> Routes {
    let scheduler = scheduler(e.db.db(), fast);
    let handler = Arc::new(Handler::new(Arc::clone(fast), Arc::clone(&scheduler)));
    let mut mux = crate::platform::api::Mux::new();
    handler.routes(&mut mux);
    Routes {
        router: mux.router(),
        scheduler,
    }
}

impl Routes {
    /// Warms `id` as `user`: the status and the `Retry-After` header.
    async fn warm(&self, user: &str, id: &str, reason: &str) -> (u16, Option<String>, Vec<u8>) {
        let target = format!("/api/v1/items/{id}/warm?reason={reason}");
        let (status, headers, body) =
            request_full(&self.router, "POST", &target, "", &HeaderMap::new(), user).await;
        let retry = headers
            .get("retry-after")
            .map(|v| v.to_str().unwrap().to_string());
        (status, retry, body)
    }

    async fn live(&self, kind: &str, key: &str) -> bool {
        self.scheduler.store().live_task(kind, key).await.unwrap()
    }

    /// The number of live warm tasks.
    async fn warm_tasks(&self, e: &Env) -> usize {
        let mut n = 0;
        for item in [&e.movie_a, &e.movie_b, &e.movie_c, &e.ep1, &e.ep2] {
            n += usize::from(self.live(KIND_WARM, &e.key(item)).await);
        }
        n
    }
}

fn error_code(body: &[u8]) -> String {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap();
    v["error"]["code"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn a_warm_queues_the_file_and_a_repeat_coalesces() {
    let e = env("wq", FastStartFields::default()).await;
    let r = routes(&e, &e.fast);
    let (status, _, body) = r.warm("u", &e.movie_a.0, "hover").await;
    assert_eq!(status, 202);
    assert!(body.is_empty());
    assert!(r.live(KIND_WARM, &e.key(&e.movie_a)).await);
    // Not a continue task: warm tasks have their own kind and lane.
    assert!(!r.live(KIND, &e.key(&e.movie_a)).await);

    assert_eq!(r.warm("u", &e.movie_a.0, "title_open").await.0, 202);
    assert_eq!(r.warm("u", &e.ep1.0, "hover").await.0, 202);
    assert_eq!(r.warm_tasks(&e).await, 2);
}

#[tokio::test]
async fn past_the_limit_is_429_and_a_queued_file_does_not_count() {
    let e = env(
        "wl",
        FastStartFields {
            prefetch_per_minute: Some(1),
            ..FastStartFields::default()
        },
    )
    .await;
    let r = routes(&e, &e.fast);
    assert_eq!(r.warm("u", &e.movie_a.0, "hover").await.0, 202);
    // Already queued: free.
    assert_eq!(r.warm("u", &e.movie_a.0, "hover").await.0, 202);
    let (status, retry, body) = r.warm("u", &e.ep1.0, "hover").await;
    assert_eq!((status, error_code(&body).as_str()), (429, "rate_limited"));
    let retry: u64 = retry.expect("Retry-After").parse().unwrap();
    assert!((1..=60).contains(&retry), "{retry}");
    assert!(!r.live(KIND_WARM, &e.key(&e.ep1)).await);
    // Each user has their own limit.
    assert_eq!(r.warm("v", &e.ep1.0, "hover").await.0, 202);
}

#[tokio::test]
async fn an_item_the_user_cannot_see_is_404() {
    let e = env("wv", FastStartFields::default()).await;
    let fast = Arc::new(FastStart::new(
        e.db.db().clone(),
        Arc::clone(&e.progress),
        Arc::clone(&e.catalog),
        Some(Arc::new(FixedAccess(vec![e.movies.id.clone()]))),
        Thresholds::new(0, progress::DEFAULT_RESUME_MAX_PERCENT),
    ));
    let r = routes(&e, &fast);
    assert_eq!(r.warm("u", &e.movie_a.0, "hover").await.0, 202);
    for id in [e.series.as_str(), e.ep1.0.as_str(), "nope"] {
        let (status, _, body) = r.warm("u", id, "hover").await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "not_found"),
            "{id}"
        );
    }
    assert_eq!(r.warm_tasks(&e).await, 1);
}

#[tokio::test]
async fn a_bad_reason_is_400() {
    let e = env("wr", FastStartFields::default()).await;
    let r = routes(&e, &e.fast);
    for reason in ["", "continue"] {
        let (status, _, body) = r.warm("u", &e.movie_a.0, reason).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "invalid_reason")
        );
    }
    let target = format!("/api/v1/items/{}/warm", e.movie_a.0);
    let (status, _, _) = request_full(&r.router, "POST", &target, "", &HeaderMap::new(), "u").await;
    assert_eq!(status, 400);
    assert_eq!(r.warm_tasks(&e).await, 0);
}

#[tokio::test]
async fn nothing_is_queued_when_off_or_not_usenet() {
    let off = env(
        "woff",
        FastStartFields {
            fast_start: Some(false),
            ..FastStartFields::default()
        },
    )
    .await;
    let r = routes(&off, &off.fast);
    assert_eq!(r.warm("u", &off.movie_a.0, "hover").await.0, 202);
    assert_eq!(r.warm_tasks(&off).await, 0);

    let no_hover = env(
        "wnh",
        FastStartFields {
            prefetch_hover: Some(false),
            ..FastStartFields::default()
        },
    )
    .await;
    let r = routes(&no_hover, &no_hover.fast);
    assert_eq!(r.warm("u", &no_hover.movie_a.0, "hover").await.0, 202);
    assert_eq!(r.warm_tasks(&no_hover).await, 0);
    // The other switch still warms.
    assert_eq!(r.warm("u", &no_hover.movie_a.0, "title_open").await.0, 202);
    assert_eq!(r.warm_tasks(&no_hover).await, 1);

    let e = env("wnu", FastStartFields::default()).await;
    let r = routes(&e, &e.fast);
    // A torrent file and a plain file.
    assert_eq!(r.warm("u", &e.movie_b.0, "hover").await.0, 202);
    assert_eq!(r.warm("u", &e.movie_c.0, "hover").await.0, 202);
    assert_eq!(r.warm_tasks(&e).await, 0);
}

#[tokio::test]
async fn a_series_warms_the_episode_play_would_start() {
    let e = env("wsr", FastStartFields::default()).await;
    let r = routes(&e, &e.fast);
    // Episode 2 in progress: the resume episode, not the first unwatched.
    e.save("a", "episode", &e.ep2, false).await;
    assert_eq!(r.warm("a", &e.series, "hover").await.0, 202);
    assert!(r.live(KIND_WARM, &e.key(&e.ep2)).await);
    assert_eq!(r.warm_tasks(&e).await, 1);

    let e = env("wsn", FastStartFields::default()).await;
    let r = routes(&e, &e.fast);
    // Nothing seen: the first episode.
    assert_eq!(r.warm("b", &e.series, "hover").await.0, 202);
    assert!(r.live(KIND_WARM, &e.key(&e.ep1)).await);
    assert_eq!(r.warm_tasks(&e).await, 1);

    let e = env("wsw", FastStartFields::default()).await;
    let r = routes(&e, &e.fast);
    // Episode 1 watched: the first unwatched.
    e.save("c", "episode", &e.ep1, true).await;
    assert_eq!(r.warm("c", &e.series, "title_open").await.0, 202);
    assert!(r.live(KIND_WARM, &e.key(&e.ep2)).await);
    assert_eq!(r.warm_tasks(&e).await, 1);
}

#[tokio::test]
async fn get_fast_start_merges_the_clients() {
    let e = env(
        "wg",
        FastStartFields {
            prefetch_title_open: Some(false),
            prefetch_hover_dwell_ms: Some(800),
            ..FastStartFields::default()
        },
    )
    .await;
    let r = routes(&e, &e.fast);
    let (status, _, body) = request_full(
        &r.router,
        "GET",
        "/api/v1/fast-start",
        "",
        &HeaderMap::new(),
        "u",
    )
    .await;
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"hover": true, "title_open": false, "hover_dwell_ms": 800})
    );
    let (status, _, _) = request_full(
        &r.router,
        "GET",
        "/api/v1/fast-start",
        "",
        &HeaderMap::new(),
        "",
    )
    .await;
    assert_eq!(status, 401);
}

#[test]
fn the_merge_takes_any_switch_and_the_shortest_dwell() {
    let a = Settings {
        prefetch_title_open: false,
        prefetch_hover_dwell_ms: 900,
        ..Settings::default()
    };
    let b = Settings {
        prefetch_hover: false,
        prefetch_hover_dwell_ms: 100,
        ..Settings::default()
    };
    let c = Settings {
        prefetch_hover_dwell_ms: 300,
        ..Settings::default()
    };
    // b's dwell does not count: hover is off there.
    assert_eq!(
        FastStartClient::merge([&a, &b]),
        FastStartClient {
            hover: true,
            title_open: true,
            hover_dwell_ms: 900
        }
    );
    assert_eq!(FastStartClient::merge([&a, &b, &c]).hover_dwell_ms, 300);
    // A client with fast start off counts for nothing.
    let off = Settings {
        fast_start: false,
        ..c
    };
    assert_eq!(FastStartClient::merge([&a, &off]).hover_dwell_ms, 900);
}

#[test]
fn all_off_is_all_false_and_the_default_dwell() {
    let off = Settings {
        fast_start: false,
        ..Settings::default()
    };
    let none = Settings {
        prefetch_hover: false,
        prefetch_title_open: false,
        ..Settings::default()
    };
    let all_off = FastStartClient {
        hover: false,
        title_open: false,
        hover_dwell_ms: DEFAULT_HOVER_DWELL_MS,
    };
    assert_eq!(FastStartClient::merge([]), all_off);
    assert_eq!(FastStartClient::merge([&off, &none]), all_off);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_warm_task_does_not_wait_while_a_stream_is_open() {
    let _signals = SIGNALS.lock().await;
    let e = env("wbs", FastStartFields::default()).await;
    let w = Want {
        file_id: e.movie_a.1.clone(),
        reason: Reason::Hover,
    };
    let _open = Activity::start();
    let outcome = tokio::time::timeout(
        StdDuration::from_secs(30),
        e.fast.prefetch(&w, &CancellationToken::new()),
    )
    .await
    .expect("it runs while the stream is open")
    .unwrap();
    assert!(
        matches!(outcome, Outcome::Filled { bytes } if bytes > 0),
        "{outcome:?}"
    );
}
