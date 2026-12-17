//! The warm routes: the file each item warms, the switches, coalescing, the
//! rate limit and visibility, and `GET /fast-start`.

use http::HeaderMap;

use super::*;
use crate::fast_start_http::Handler;
use moss_download::fast_start::DEFAULT_HOVER_DWELL_MS;
use moss_playback::progress::testenv::request_full;

struct Routes {
    router: axum::routing::Router,
    scheduler: Arc<Scheduler>,
}

fn routes(e: &Env, fast: &Arc<FastStart>) -> Routes {
    let scheduler = scheduler(e.db.db(), fast);
    let handler = Arc::new(Handler::new(Arc::clone(fast), Arc::clone(&scheduler)));
    let mut mux = moss_platform::api::Mux::new();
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

#[tokio::test]
async fn a_series_warms_the_episode_play_would_start() {
    let e = env("wsr", DownloaderSettings::default()).await;
    let r = routes(&e, &e.fast);
    // Episode 2 in progress: the resume episode, not the first unwatched.
    e.save("a", "episode", &e.ep2, false).await;
    assert_eq!(r.warm("a", &e.series, "hover").await.0, 202);
    assert!(r.live(KIND_WARM, &e.key(&e.ep2)).await);
    assert_eq!(r.warm_tasks(&e).await, 1);

    let e = env("wsn", DownloaderSettings::default()).await;
    let r = routes(&e, &e.fast);
    // Nothing seen: the first episode.
    assert_eq!(r.warm("b", &e.series, "hover").await.0, 202);
    assert!(r.live(KIND_WARM, &e.key(&e.ep1)).await);
    assert_eq!(r.warm_tasks(&e).await, 1);

    let e = env("wsw", DownloaderSettings::default()).await;
    let r = routes(&e, &e.fast);
    // Episode 1 watched: the first unwatched.
    e.save("c", "episode", &e.ep1, true).await;
    assert_eq!(r.warm("c", &e.series, "title_open").await.0, 202);
    assert!(r.live(KIND_WARM, &e.key(&e.ep2)).await);
    assert_eq!(r.warm_tasks(&e).await, 1);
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
    let e = env("wbs", DownloaderSettings::default()).await;
    let w = Want {
        file_id: e.movie_a.1.clone(),
        reason: Reason::Hover,
    };
    let _open = e.stream_open().await;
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
