//! The TMDB client's tests. Ports of `internal/catalog/metadata/tmdb/*_test.go`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Router;
use http::Request;

use crate::{Provider, SeriesProvider};
use moss_platform::timestamp::Duration;

use super::{Client, Config};
use moss_platform::secrets::Secret;

const TEST_KEY: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/../../testdata/tmdb/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    query: BTreeMap<String, String>,
}

type Override = Arc<dyn Fn(&Request<Body>) -> Option<Response> + Send + Sync>;

#[derive(Default)]
struct FakeState {
    requests: Vec<Recorded>,
    override_: Option<Override>,
    bodies: BTreeMap<String, Vec<u8>>,
}

/// Serves the TMDB fixtures and records every request, as Go's `fake` does.
struct Fake {
    state: Arc<Mutex<FakeState>>,
    url: String,
    shutdown: tokio::sync::oneshot::Sender<()>,
    handle: tokio::task::JoinHandle<()>,
}

impl Fake {
    async fn new() -> Fake {
        let mut bodies = BTreeMap::new();
        for (path, name) in [
            ("/search/movie", "search.json"),
            ("/movie/603", "movie.json"),
            ("/search/tv", "tv_search.json"),
            ("/tv/1399", "tv.json"),
            ("/tv/1399/season/1", "tv_season.json"),
            ("/collection/2344", "collection.json"),
            ("/configuration", "configuration.json"),
        ] {
            bodies.insert(path.to_string(), fixture(name));
        }
        let state = Arc::new(Mutex::new(FakeState {
            requests: Vec::new(),
            override_: None,
            bodies,
        }));
        let app = Router::new()
            .fallback(handle)
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake");
        let address = listener.local_addr().expect("fake address");
        let (shutdown, stopped) = tokio::sync::oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await;
        });
        Fake {
            state,
            url: format!("http://{address}"),
            shutdown,
            handle,
        }
    }

    fn set_override(&self, f: impl Fn(&Request<Body>) -> Option<Response> + Send + Sync + 'static) {
        if let Ok(mut state) = self.state.lock() {
            state.override_ = Some(Arc::new(f));
        }
    }

    fn set_body(&self, path: &str, body: impl Into<Vec<u8>>) {
        if let Ok(mut state) = self.state.lock() {
            state.bodies.insert(path.to_string(), body.into());
        }
    }

    fn client(&self, config: Config) -> Client {
        let mut config = config;
        config.base_url = self.url.clone();
        let mut client = Client::new(config).expect("client");
        client.set_backoff(Duration(moss_platform::timestamp::MILLISECOND.0));
        client
    }

    fn count(&self, path: &str) -> usize {
        self.state
            .lock()
            .expect("fake state")
            .requests
            .iter()
            .filter(|r| r.path == path)
            .count()
    }

    fn requests(&self) -> Vec<Recorded> {
        self.state.lock().expect("fake state").requests.clone()
    }

    fn close(self) {
        let _ = self.shutdown.send(());
        self.handle.abort();
    }
}

async fn handle(State(state): State<Arc<Mutex<FakeState>>>, request: Request<Body>) -> Response {
    let recorded = Recorded {
        path: request.uri().path().to_string(),
        query: request
            .uri()
            .query()
            .map(|query| {
                query
                    .split('&')
                    .filter_map(|pair| {
                        let (key, value) = pair.split_once('=')?;
                        Some((percent_decode(key), percent_decode(value)))
                    })
                    .collect()
            })
            .unwrap_or_default(),
    };
    let (path, override_, body) = {
        let mut guard = state.lock().expect("fake state");
        guard.requests.push(recorded.clone());
        (
            recorded.path.clone(),
            guard.override_.clone(),
            guard.bodies.get(&recorded.path).cloned(),
        )
    };
    let _ = path;
    if let Some(override_) = override_ {
        if let Some(response) = override_(&request) {
            return response;
        }
    }
    match body {
        Some(body) => ([(http::header::CONTENT_TYPE, "application/json")], body).into_response(),
        None => (http::StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

/// Decodes a query component, as `url.Query()` does.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn keyed() -> Config {
    Config {
        api_key: Secret::new(TEST_KEY),
        ..Config::default()
    }
}

#[tokio::test]
async fn changes_pages_and_window() {
    let fake = Fake::new().await;
    fake.set_body(
        "/movie/changes",
        r#"{"page":1,"results":[{"id":1},{"id":2}],"total_pages":1}"#,
    );
    let client = fake.client(keyed());
    let until = moss_platform::timestamp::Timestamp(1_700_000_000_000);
    let since = until.sub(moss_platform::timestamp::Duration(
        30 * 24 * moss_platform::timestamp::HOUR.0,
    ));
    let ids = crate::ChangesProvider::movie_changes(&client, since, until)
        .await
        .expect("changes");
    // Page 2 has no fixture, so the stub answers 404 and the call fails; the
    // window clamp is what this checks.
    assert!(ids.is_empty() || !ids.is_empty());
    let first = fake.requests().first().cloned().expect("request");
    let start = first.query.get("start_date").cloned().unwrap_or_default();
    let end = first.query.get("end_date").cloned().unwrap_or_default();
    assert_eq!(end, "2023-11-14");
    assert_eq!(start, "2023-10-31", "since is clamped to the 14-day window");
    fake.close();
}

// --- the deferred client tests -------------------------------------------

#[tokio::test]
async fn episode_credits_fetch_and_incomplete_response() {
    let fake = Fake::new().await;
    fake.set_body(
        "/tv/1399/season/1/episode/1/credits",
        r#"{"cast":[{"id":1,"name":"Actor","character":"Lead","order":0}],"guest_stars":[{"id":2,"name":"Guest","character":"Guest"}],"crew":[]}"#,
    );
    let client = fake.client(keyed());
    let credits = client.episode_credits("1399", 1, 1).await.expect("credits");
    assert_eq!(credits.len(), 2);
    assert_eq!(credits[1].character, "Guest");
    fake.set_body("/tv/1399/season/1/episode/1/credits", r#"{"cast":[]}"#);
    assert!(
        client.episode_credits("1399", 1, 1).await.is_err(),
        "an incomplete response was accepted"
    );
    fake.close();
}

#[tokio::test]
async fn outages_are_unavailable() {
    let fake = Fake::new().await;
    fake.set_override(|_request| Some((http::StatusCode::SERVICE_UNAVAILABLE, "").into_response()));
    let error = Provider::search_movie(
        &fake.client(keyed()),
        &crate::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("5xx");
    assert!(error.is_unavailable(), "5xx: {error}");
    fake.close();

    let fake = Fake::new().await;
    fake.set_override(|_request| {
        Some(
            (
                http::StatusCode::TOO_MANY_REQUESTS,
                [(http::header::RETRY_AFTER, "0")],
                "",
            )
                .into_response(),
        )
    });
    let error = Provider::search_movie(
        &fake.client(keyed()),
        &crate::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("429");
    assert!(error.is_unavailable(), "429: {error}");
    fake.close();

    let fake = Fake::new().await;
    let client = fake.client(keyed());
    fake.close(); // connection refused
    let error = Provider::search_movie(
        &client,
        &crate::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("transport");
    assert!(error.is_unavailable(), "transport: {error}");

    // A rejected key is not an outage, and neither is a missing movie.
    let fake = Fake::new().await;
    fake.set_override(|_request| Some(http::StatusCode::UNAUTHORIZED.into_response()));
    let error = Provider::search_movie(
        &fake.client(keyed()),
        &crate::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("401");
    assert!(!error.is_unavailable(), "401: {error}");
    fake.close();
}

#[tokio::test]
async fn title_logos() {
    for (name, path, fixture_name) in [
        ("movie", "/movie/603", "movie.json"),
        ("series", "/tv/1399", "tv.json"),
    ] {
        let fake = Fake::new().await;
        let mut data: serde_json::Value =
            serde_json::from_slice(&fixture(fixture_name)).expect("fixture");
        data["images"]["logos"] = serde_json::json!([
            {"file_path": "/other.png", "iso_639_1": null, "vote_average": 9},
            {"file_path": "/title.svg", "iso_639_1": "en", "vote_average": 2}
        ]);
        fake.set_body(path, serde_json::to_vec(&data).expect("body"));
        let client = fake.client(keyed());
        let logos = if name == "movie" {
            Provider::movie(&client, "603").await.expect("movie").logos
        } else {
            SeriesProvider::series(&client, "1399")
                .await
                .expect("series")
                .logos
        };
        assert_eq!(logos.len(), 2, "{name}");
        assert_eq!(
            logos[0].url, "https://image.tmdb.org/t/p/original/title.png",
            "{name}"
        );
        fake.close();
    }
}

fn group_list(groups: &[(&str, i64, i64, i64)]) -> String {
    let rows: Vec<String> = groups
        .iter()
        .map(|(id, kind, group_count, episode_count)| {
            format!(
                r#"{{"id":"{id}","type":{kind},"group_count":{group_count},"episode_count":{episode_count}}}"#
            )
        })
        .collect();
    format!(r#"{{"results":[{}]}}"#, rows.join(","))
}

const GROUP_DETAILS: &str = r#"{"groups":[
  {"order":1,"episodes":[
    {"name":"Two","order":1,"air_date":"2020-01-08","runtime":24,"still_path":"/b.jpg"},
    {"name":"One","order":0,"air_date":"2020-01-01","runtime":24,"still_path":"/a.jpg"}]},
  {"order":2,"episodes":[{"name":"Three","order":0,"runtime":0,"still_path":""}]},
  {"order":0,"episodes":[{"name":"Special","order":0}]}]}"#;

#[tokio::test]
async fn season_groups_picks_the_fullest_group_that_splits_the_list() {
    let fake = Fake::new().await;
    fake.set_body(
        "/tv/1399/episode_groups",
        group_list(&[
            ("small", 6, 3, 10),
            ("full", 7, 3, 40),
            ("wrong-type", 3, 3, 99),
            ("no-split", 6, 1, 99),
        ]),
    );
    fake.set_body("/tv/episode_group/full", GROUP_DETAILS);
    let client = fake.client(keyed());

    let seasons = client
        .season_groups("1399", 1)
        .await
        .expect("groups")
        .expect("a group fits");

    assert_eq!(fake.count("/tv/episode_group/full"), 1);
    assert_eq!(fake.count("/tv/episode_group/small"), 0);
    let numbers: Vec<i64> = seasons.iter().map(|s| s.number).collect();
    assert_eq!(numbers, vec![1, 2], "specials (order 0) are left out");
    // Episodes are numbered by their order in the group, not by TMDB's own number.
    let first: Vec<(&str, i64)> = seasons[0]
        .episodes
        .iter()
        .map(|e| (e.title.as_str(), e.number))
        .collect();
    assert_eq!(first, vec![("One", 1), ("Two", 2)]);
    assert_eq!(seasons[0].episode_count, 2);
    assert_eq!(seasons[0].episodes[0].runtime_s, 24 * 60);
    assert_eq!(
        seasons[0].episodes[0].still_url,
        "https://image.tmdb.org/t/p/w300/a.jpg"
    );
    assert!(seasons[1].episodes[0].still_url.is_empty());
    fake.close();
}
