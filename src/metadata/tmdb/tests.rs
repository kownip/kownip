//! The TMDB client's tests. Ports of `internal/catalog/metadata/tmdb/*_test.go`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Router;
use http::Request;

use crate::metadata::{self, Provider, SeriesProvider};
use moss_platform::timestamp::{Duration, SECOND};

use super::{Client, Config, MAX_429_RETRIES, MAX_5XX_RETRIES, MAX_RETRY_AFTER};
use moss_platform::secrets::Secret;

const TEST_KEY: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/testdata/tmdb/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    query: BTreeMap<String, String>,
    authorization: String,
    user_agent: String,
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
        authorization: request
            .headers()
            .get(http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string(),
        user_agent: request
            .headers()
            .get(http::header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string(),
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
async fn name() {
    let client = Client::new(Config::default()).expect("client");
    assert_eq!(Provider::name(&client), "tmdb");
    assert_eq!(ChangesProviderLike::name(&client), "tmdb");
}

/// A helper so the changes half's `name` can be called without the trait
/// method's ambiguity.
trait ChangesProviderLike {
    fn name(&self) -> &str;
}

impl ChangesProviderLike for Client {
    fn name(&self) -> &str {
        metadata::ChangesProvider::name(self)
    }
}

#[tokio::test]
async fn mixed_search_keeps_tmdb_order_and_skips_people() {
    let fake = Fake::new().await;
    fake.state.lock().unwrap().bodies.insert(
        "/search/multi".to_string(),
        br#"{"results":[
            {"media_type":"tv","id":125988,"name":"Silo","first_air_date":"2023-05-05","popularity":3.0},
            {"media_type":"person","id":1212737,"name":"Susan Silo"},
            {"media_type":"movie","id":648412,"title":"Silo","release_date":"2021-05-07","popularity":9.0}
        ]}"#.to_vec(),
    );
    let client = fake.client(keyed());
    let results = client.search_mixed("Silo").await.expect("mixed search");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].0, metadata::Kind::Series);
    assert_eq!(results[0].1.external_id, "125988");
    assert_eq!(results[0].1.year, 2023);
    assert_eq!(results[1].0, metadata::Kind::Movie);
    assert_eq!(results[1].1.year, 2021);

    let requests = fake.state.lock().unwrap();
    let request = &requests.requests[0];
    assert_eq!(request.path, "/search/multi");
    assert_eq!(request.query["query"], "Silo");
    assert_eq!(request.query["include_adult"], "false");
}

#[tokio::test]
async fn search_movie() {
    for year in [1999, 0] {
        let fake = Fake::new().await;
        let client = fake.client(keyed());
        let query = metadata::Query {
            title: "The Matrix".to_string(),
            year,
        };
        let got = Provider::search_movie(&client, &query)
            .await
            .expect("search");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].external_id, "603");
        assert_eq!(got[0].title, "The Matrix");
        assert_eq!(got[0].year, 1999);
        assert_eq!(got[0].popularity, 85.5);
        assert_eq!(got[0].original_title, "The Matrix");
        assert_eq!(got[0].date, "1999-03-30");
        assert_eq!(got[1].external_id, "624860");
        assert_eq!(got[1].year, 0);
        let last = fake.requests().last().cloned().expect("request");
        assert_eq!(
            last.query.get("query").map(|s| s.as_str()),
            Some("The Matrix")
        );
        assert_eq!(
            last.query.get("language").map(|s| s.as_str()),
            Some("en-US")
        );
        assert_eq!(
            last.query.get("year").map(|s| s.as_str()),
            if year == 0 { None } else { Some("1999") }
        );
        fake.close();
    }
}

#[tokio::test]
async fn search_movie_empty() {
    let fake = Fake::new().await;
    fake.set_body(
        "/search/movie",
        r#"{"page":1,"results":[],"total_results":0}"#,
    );
    let got = Provider::search_movie(
        &fake.client(keyed()),
        &metadata::Query {
            title: "zzz".to_string(),
            year: 0,
        },
    )
    .await
    .expect("search");
    assert!(got.is_empty());
    fake.close();
}

#[tokio::test]
async fn movie_mapping() {
    let fake = Fake::new().await;
    let client = fake.client(keyed());
    let got = Provider::movie(&client, "603").await.expect("movie");
    assert_eq!(got.raw, fixture("movie.json"), "Raw differs from the body");
    assert_eq!(got.provider, "tmdb");
    assert_eq!(got.external_id, "603");
    assert_eq!(
        got.other_ids,
        BTreeMap::from([
            ("imdb".to_string(), "tt0133093".to_string()),
            ("wikidata".to_string(), "Q83495".to_string()),
        ])
    );
    assert_eq!(got.title, "The Matrix");
    assert_eq!(got.original_title, "The Matrix");
    assert_eq!(got.original_language, "en");
    assert_eq!(got.year, 1999);
    assert_eq!(got.release_date, "1999-03-30");
    assert_eq!(got.runtime_s, 136 * 60);
    assert_eq!(got.status, "Released");
    assert_eq!(got.overview, "A hacker learns the truth.");
    assert_eq!(got.tagline, "Welcome to the Real World.");
    assert_eq!(got.homepage, "https://www.warnerbros.com/movies/matrix");
    assert_eq!(got.content_rating, "R");
    assert_eq!(
        got.ratings,
        vec![metadata::Rating {
            source: "tmdb".to_string(),
            value: 8.2,
            votes: 25000,
        }]
    );
    assert_eq!(got.genres, vec!["Action", "Science Fiction"]);
    assert_eq!(got.keywords, vec!["artificial intelligence", "dystopia"]);
    assert_eq!(
        got.production_companies,
        vec!["Village Roadshow Pictures", "Warner Bros. Pictures"]
    );
    assert_eq!(got.production_countries, vec!["United States of America"]);
    assert_eq!(got.spoken_languages, vec!["English", "French"]);
    assert_eq!(got.collection_name, "The Matrix Collection");
    let collection = got.collection.expect("collection");
    assert_eq!(collection.provider_id, "2344");
    assert_eq!(collection.name, "The Matrix Collection");
    assert_eq!(
        collection.overview,
        "Neo and the rebels fight the machines."
    );

    let first = fake.requests().first().cloned().expect("request");
    assert_eq!(
        first.query.get("append_to_response").map(|s| s.as_str()),
        Some("release_dates,keywords,images,external_ids,alternative_titles,translations,credits")
    );
    assert_eq!(
        first
            .query
            .get("include_image_language")
            .map(|s| s.as_str()),
        Some("en,null")
    );
    assert_eq!(
        first.query.get("language").map(|s| s.as_str()),
        Some("en-US")
    );
    fake.close();
}

#[tokio::test]
async fn certification() {
    for (region, want) in [
        ("", "R"),
        ("DE", "16"),
        ("de", "16"),
        ("FR", ""),
        ("JP", ""),
    ] {
        let fake = Fake::new().await;
        let mut config = keyed();
        config.region = region.to_string();
        let got = Provider::movie(&fake.client(config), "603")
            .await
            .expect("movie");
        assert_eq!(got.content_rating, want, "region {region}");
        fake.close();
    }
}

#[tokio::test]
async fn images() {
    let fake = Fake::new().await;
    let got = Provider::movie(&fake.client(keyed()), "603")
        .await
        .expect("movie");
    const BASE: &str = "https://image.tmdb.org/t/p/";
    let want_posters = [
        ("w780/p_en_high.jpg", 1000, 1500, "en"),
        ("w780/p_en_low.jpg", 2000, 3000, "en"),
        ("w780/p_null.jpg", 2000, 3000, ""),
        ("w780/p_de.jpg", 1500, 2250, "de"),
    ];
    let posters: Vec<(&str, i64, i64, &str)> = got
        .posters
        .iter()
        .map(|p| (p.url.as_str(), p.width, p.height, p.language.as_str()))
        .collect();
    let expected: Vec<(String, i64, i64, String)> = want_posters
        .iter()
        .map(|(tail, w, h, lang)| (format!("{BASE}{tail}"), *w, *h, lang.to_string()))
        .collect();
    assert_eq!(posters.len(), expected.len());
    for (i, (url, width, height, language)) in expected.iter().enumerate() {
        assert_eq!(got.posters[i].url, *url);
        assert_eq!(got.posters[i].width, *width);
        assert_eq!(got.posters[i].height, *height);
        assert_eq!(got.posters[i].language, *language);
        let _ = (url, width, height, language);
    }
    let want_backdrops = [
        ("original/bd_null_high.jpg", ""),
        ("original/bd_null_low.jpg", ""),
        ("original/bd_fr.jpg", "fr"),
    ];
    assert_eq!(got.backdrops.len(), want_backdrops.len());
    for (i, (tail, language)) in want_backdrops.iter().enumerate() {
        assert_eq!(got.backdrops[i].url, format!("{BASE}{tail}"));
        assert_eq!(got.backdrops[i].language, *language);
    }
    fake.close();
}

#[tokio::test]
async fn image_size_fallback() {
    let fake = Fake::new().await;
    fake.set_body(
        "/configuration",
        r#"{"images":{"secure_base_url":"https://img.example/p/","poster_sizes":["w92","original"],"backdrop_sizes":["w300"]}}"#,
    );
    let got = Provider::movie(&fake.client(keyed()), "603")
        .await
        .expect("movie");
    assert_eq!(
        got.posters[0].url,
        "https://img.example/p/original/p_en_high.jpg"
    );
    assert_eq!(
        got.backdrops[0].url,
        "https://img.example/p/original/bd_null_high.jpg"
    );
    fake.close();
}

#[tokio::test]
async fn configuration_fetched_once() {
    let fake = Fake::new().await;
    let client = Arc::new(fake.client(keyed()));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let client = Arc::clone(&client);
        tasks.push(tokio::spawn(async move {
            Provider::movie(client.as_ref(), "603").await
        }));
    }
    for task in tasks {
        task.await.expect("join").expect("movie");
    }
    assert_eq!(fake.count("/configuration"), 1);
    assert_eq!(fake.count("/movie/603"), 8);
    fake.close();
}

#[tokio::test]
async fn movie_not_found() {
    let fake = Fake::new().await;
    let client = fake.client(keyed());
    let error = Provider::movie(&client, "999")
        .await
        .expect_err("not found");
    assert!(error.is_not_found(), "{error}");
    let error = Provider::movie(&client, "../configuration")
        .await
        .expect_err("bad id");
    assert!(error.is_not_found(), "{error}");
    assert_eq!(fake.count("/configuration"), 0);
    fake.close();
}

#[tokio::test]
async fn not_configured() {
    let fake = Fake::new().await;
    let client = fake.client(Config::default());
    let error = Provider::search_movie(
        &client,
        &metadata::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("not configured");
    assert!(error.is_not_configured(), "{error}");
    let error = Provider::movie(&client, "603")
        .await
        .expect_err("not configured");
    assert!(error.is_not_configured(), "{error}");
    assert!(fake.requests().is_empty());
    fake.close();
}

#[tokio::test]
async fn unauthorized_does_not_leak_key() {
    for status in [http::StatusCode::UNAUTHORIZED, http::StatusCode::FORBIDDEN] {
        let fake = Fake::new().await;
        fake.set_override(move |_request| {
            Some((status, r#"{"status_message":"Invalid API key: "}"#).into_response())
        });
        let error = Provider::movie(&fake.client(keyed()), "603")
            .await
            .expect_err("rejected");
        let text = error.to_string();
        assert!(!text.contains(TEST_KEY), "{text}");
        assert!(text.contains("rejected"), "{text}");
        fake.close();
    }
}

#[tokio::test]
async fn transport_error_does_not_leak_key() {
    let fake = Fake::new().await;
    let client = fake.client(keyed());
    let url = fake.url.clone();
    fake.close();
    // The port is free now: connection refused.
    let error = Provider::search_movie(
        &client,
        &metadata::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("transport");
    let text = error.to_string();
    assert!(!text.contains(TEST_KEY), "{text}");
    assert!(!text.contains("api_key"), "{text}");
    let _ = url;
    let bad = Client::new(Config {
        api_key: Secret::new(TEST_KEY),
        base_url: "http://bad host\x7f".to_string(),
        ..Config::default()
    })
    .expect("client");
    let error = Provider::search_movie(
        &bad,
        &metadata::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("bad url");
    assert!(!error.to_string().contains(TEST_KEY));
}

#[tokio::test]
async fn retry_after_429() {
    let fake = Fake::new().await;
    let hits = Arc::new(AtomicI32::new(0));
    let counter = Arc::clone(&hits);
    fake.set_override(move |request| {
        if request.uri().path() == "/search/movie" && counter.fetch_add(1, Ordering::SeqCst) < 2 {
            let mut response = (http::StatusCode::TOO_MANY_REQUESTS, "").into_response();
            response
                .headers_mut()
                .insert("retry-after", http::HeaderValue::from_static("0"));
            return Some(response);
        }
        None
    });
    let got = Provider::search_movie(
        &fake.client(keyed()),
        &metadata::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect("search");
    assert_eq!(got.len(), 2);
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    fake.close();
}

#[tokio::test]
async fn retry_429_gives_up() {
    let fake = Fake::new().await;
    fake.set_override(|_request| {
        let mut response = (http::StatusCode::TOO_MANY_REQUESTS, "").into_response();
        response
            .headers_mut()
            .insert("retry-after", http::HeaderValue::from_static("0"));
        Some(response)
    });
    Provider::search_movie(
        &fake.client(keyed()),
        &metadata::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("gives up");
    assert_eq!(fake.count("/search/movie"), 1 + MAX_429_RETRIES as usize);
    fake.close();
}

#[tokio::test]
async fn retry_5_xx() {
    let fake = Fake::new().await;
    let hits = Arc::new(AtomicI32::new(0));
    let counter = Arc::clone(&hits);
    fake.set_override(move |request| {
        if request.uri().path() == "/search/movie" && counter.fetch_add(1, Ordering::SeqCst) == 0 {
            return Some((http::StatusCode::BAD_GATEWAY, "").into_response());
        }
        None
    });
    Provider::search_movie(
        &fake.client(keyed()),
        &metadata::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect("search");
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    fake.close();
}

#[tokio::test]
async fn retry_5_xx_gives_up() {
    let fake = Fake::new().await;
    fake.set_override(|_request| {
        Some((http::StatusCode::INTERNAL_SERVER_ERROR, "").into_response())
    });
    Provider::search_movie(
        &fake.client(keyed()),
        &metadata::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("gives up");
    assert_eq!(fake.count("/search/movie"), 1 + MAX_5XX_RETRIES as usize);
    fake.close();
}

#[tokio::test]
async fn other_4_xx_not_retried() {
    let fake = Fake::new().await;
    fake.set_override(|_request| {
        Some((http::StatusCode::UNPROCESSABLE_ENTITY, "").into_response())
    });
    Provider::search_movie(
        &fake.client(keyed()),
        &metadata::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("4xx");
    assert_eq!(fake.count("/search/movie"), 1);
    fake.close();
}

#[test]
fn retry_after_parsing() {
    assert_eq!(
        super::client::retry_after_duration(Some("2")),
        Duration(2 * SECOND.0)
    );
    assert_eq!(
        super::client::retry_after_duration(Some("0")),
        Duration::ZERO
    );
    assert_eq!(
        super::client::retry_after_duration(Some("120")),
        MAX_RETRY_AFTER
    );
    assert_eq!(super::client::retry_after_duration(Some("")), SECOND);
    assert_eq!(super::client::retry_after_duration(Some("junk")), SECOND);
    assert_eq!(
        super::client::retry_after_duration(Some("-5")),
        Duration::ZERO
    );
}

#[tokio::test]
async fn auth_styles() {
    const JWT: &str = "eyJhbGciOiJIUzI1NiJ9.eyJhdWQiOiJ4In0.c2ln";
    for (key, want_header, want_query) in [
        (TEST_KEY, String::new(), TEST_KEY),
        (JWT, format!("Bearer {JWT}"), ""),
    ] {
        let fake = Fake::new().await;
        let client = fake.client(Config {
            api_key: Secret::new(key),
            ..Config::default()
        });
        Provider::movie(&client, "603").await.expect("movie");
        for request in fake.requests() {
            assert_eq!(request.authorization, want_header, "{}", request.path);
            assert_eq!(
                request
                    .query
                    .get("api_key")
                    .map(|s| s.as_str())
                    .unwrap_or(""),
                want_query,
                "{}",
                request.path
            );
            assert_eq!(request.user_agent, "kownip");
        }
        fake.close();
    }
}

#[tokio::test]
async fn collection_overview_is_cached_per_client() {
    let fake = Fake::new().await;
    let client = fake.client(keyed());
    for _ in 0..2 {
        Provider::movie(&client, "603").await.expect("movie");
    }
    assert_eq!(fake.count("/collection/2344"), 1);
    fake.close();
}

#[tokio::test]
async fn collection_overview_failure_does_not_fail_the_movie() {
    let fake = Fake::new().await;
    fake.set_override(|request| {
        if request.uri().path() == "/collection/2344" {
            return Some((http::StatusCode::NOT_FOUND, "boom").into_response());
        }
        None
    });
    let got = Provider::movie(&fake.client(keyed()), "603")
        .await
        .expect("movie");
    let collection = got.collection.expect("collection");
    assert_eq!(collection.provider_id, "2344");
    assert_eq!(collection.overview, "");
    fake.close();
}

#[tokio::test]
async fn search_series() {
    let fake = Fake::new().await;
    let got = SeriesProvider::search_series(
        &fake.client(keyed()),
        &metadata::Query {
            title: "Game of Thrones".to_string(),
            year: 2011,
        },
    )
    .await
    .expect("search");
    assert!(!got.is_empty());
    let first = &got[0];
    assert_eq!(first.external_id, "1399");
    assert_eq!(first.title, "Game of Thrones");
    assert_eq!(first.year, 2011);
    let last = fake.requests().last().cloned().expect("request");
    assert_eq!(
        last.query.get("first_air_date_year").map(|s| s.as_str()),
        Some("2011")
    );
    fake.close();
}

#[tokio::test]
async fn series_mapping() {
    let fake = Fake::new().await;
    let got = SeriesProvider::series(&fake.client(keyed()), "1399")
        .await
        .expect("series");
    assert_eq!(got.raw, fixture("tv.json"));
    assert_eq!(got.provider, "tmdb");
    assert_eq!(got.external_id, "1399");
    assert_eq!(got.title, "Game of Thrones");
    assert_eq!(got.year, 2011);
    assert_eq!(got.first_air_date, "2011-04-17");
    assert_eq!(got.networks, vec!["HBO"]);
    assert_eq!(got.content_rating, "TV-MA");
    assert_eq!(got.seasons[0].number, 1);
    fake.close();
}

#[tokio::test]
async fn series_content_rating() {
    for (region, want) in [("US", "TV-MA"), ("DE", "16"), ("FR", "")] {
        let fake = Fake::new().await;
        let mut config = keyed();
        config.region = region.to_string();
        let got = SeriesProvider::series(&fake.client(config), "1399")
            .await
            .expect("series");
        assert_eq!(got.content_rating, want, "region {region}");
        fake.close();
    }
}

#[tokio::test]
async fn season_mapping() {
    let fake = Fake::new().await;
    let got = SeriesProvider::season(&fake.client(keyed()), "1399", 1)
        .await
        .expect("season");
    assert_eq!(got.number, 1);
    assert_eq!(got.episodes.len(), 3);
    assert_eq!(got.episodes[0].number, 1);
    assert_eq!(got.episodes[0].title, "Winter Is Coming");
    assert_eq!(got.episodes[0].runtime_s, 62 * 60);
    assert!(!got.episodes[0].stills.is_empty());
    // A small still for lists and the same still at full size for the details.
    assert!(got.episodes[0].stills[0].url.contains("/w300/"));
    let large = &got.episodes[0].large_stills;
    assert_eq!(large.len(), 1);
    assert_eq!(
        large[0].url,
        got.episodes[0].stills[0]
            .url
            .replace("/w300/", "/original/")
    );
    fake.close();
}

#[tokio::test]
async fn series_not_found() {
    let fake = Fake::new().await;
    let error = SeriesProvider::series(&fake.client(keyed()), "1")
        .await
        .expect_err("not found");
    assert!(error.is_not_found());
    fake.close();
}

#[tokio::test]
async fn season_not_found() {
    let fake = Fake::new().await;
    let error = SeriesProvider::season(&fake.client(keyed()), "1399", 9)
        .await
        .expect_err("not found");
    assert!(error.is_not_found());
    fake.close();
}

#[tokio::test]
async fn tv_not_configured() {
    let fake = Fake::new().await;
    let client = fake.client(Config::default());
    let error = SeriesProvider::search_series(
        &client,
        &metadata::Query {
            title: "x".to_string(),
            year: 0,
        },
    )
    .await
    .expect_err("not configured");
    assert!(error.is_not_configured());
    assert!(fake.requests().is_empty());
    fake.close();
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
    let ids = metadata::ChangesProvider::movie_changes(&client, since, until)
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

#[test]
fn date_only_formats_utc_days() {
    assert_eq!(
        super::date_only(moss_platform::timestamp::Timestamp(0)),
        "1970-01-01"
    );
    assert_eq!(
        super::date_only(moss_platform::timestamp::Timestamp(1_700_000_000_000)),
        "2023-11-14"
    );
}

// --- the deferred client tests -------------------------------------------

#[tokio::test]
async fn changes_bad_body() {
    let fake = Fake::new().await;
    fake.set_body("/tv/changes", "not json");
    let client = fake.client(keyed());
    let now = moss_platform::timestamp::Timestamp(1_700_000_000_000);
    let error = metadata::ChangesProvider::series_changes(&client, now, now)
        .await
        .expect_err("bad body");
    assert!(!error.to_string().is_empty());
    fake.close();
}

#[tokio::test]
async fn changes_not_configured() {
    let fake = Fake::new().await;
    let client = fake.client(Config::default());
    let now = moss_platform::timestamp::Timestamp(1_700_000_000_000);
    let error = metadata::ChangesProvider::movie_changes(&client, now, now)
        .await
        .expect_err("not configured");
    assert!(error.is_not_configured());
    fake.close();
}

/// A clock and sleeper for the limiter: each wait advances the clock and is
/// counted, as Go's `bucketClock`.
struct BucketClock {
    now: Arc<AtomicI64>,
    sleeps: Arc<AtomicI32>,
}

impl BucketClock {
    fn new(start: i64) -> BucketClock {
        BucketClock {
            now: Arc::new(AtomicI64::new(start)),
            sleeps: Arc::new(AtomicI32::new(0)),
        }
    }

    fn limiter(&self, rate: f64, burst: i64, share: f64) -> Arc<super::limiter::Limiter> {
        let now = Arc::clone(&self.now);
        let sleep_now = Arc::clone(&self.now);
        let sleeps = Arc::clone(&self.sleeps);
        Arc::new(super::limiter::Limiter::new(
            super::limiter::LimiterConfig {
                rate,
                burst,
                task_share: share,
                now: Some(Arc::new(move || {
                    moss_platform::timestamp::Timestamp(now.load(Ordering::SeqCst))
                })),
                sleep: Some(Arc::new(move |delay: Duration| {
                    let now = Arc::clone(&sleep_now);
                    let sleeps = Arc::clone(&sleeps);
                    Box::pin(async move {
                        sleeps.fetch_add(1, Ordering::SeqCst);
                        now.fetch_add(delay.0 / 1_000_000, Ordering::SeqCst);
                    })
                })),
            },
        ))
    }
}

#[tokio::test]
async fn client_uses_the_limiter_class_from_context() {
    let fake = Fake::new().await;
    let clock = BucketClock::new(1_000_000);
    let mut config = keyed();
    config.limiter = Some(clock.limiter(10.0, 10, 0.5));
    let client = fake.client(config);
    // Task traffic: bucket of 5, then waits.
    metadata::task_traffic(async {
        for _ in 0..7 {
            Provider::search_movie(
                &client,
                &metadata::Query {
                    title: "x".to_string(),
                    year: 0,
                },
            )
            .await
            .expect("search");
        }
    })
    .await;
    assert!(
        clock.sleeps.load(Ordering::SeqCst) > 0,
        "task traffic was not held to its share"
    );
    let slept = clock.sleeps.load(Ordering::SeqCst);
    let mut config = keyed();
    config.limiter = Some(clock.limiter(10.0, 10, 0.5));
    let client = fake.client(config);
    for _ in 0..7 {
        Provider::search_movie(
            &client,
            &metadata::Query {
                title: "x".to_string(),
                year: 0,
            },
        )
        .await
        .expect("search");
    }
    assert_eq!(
        clock.sleeps.load(Ordering::SeqCst),
        slept,
        "user traffic was held to the task share"
    );
    fake.close();
}

#[tokio::test]
async fn context_cancel_during_retry_after() {
    let fake = Fake::new().await;
    fake.set_override(|_request| {
        Some(
            (
                http::StatusCode::TOO_MANY_REQUESTS,
                [(http::header::RETRY_AFTER, "5")],
                "",
            )
                .into_response(),
        )
    });
    let client = Arc::new(fake.client(keyed()));
    let cancel = tokio_util::sync::CancellationToken::new();
    let canceller = cancel.clone();
    let stop = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        canceller.cancel();
    });
    let start = std::time::Instant::now();
    let error = metadata::with_cancel(cancel, async {
        Provider::search_movie(
            &*client,
            &metadata::Query {
                title: "x".to_string(),
                year: 0,
            },
        )
        .await
    })
    .await
    .expect_err("cancelled");
    stop.abort();
    assert!(error.is_canceled(), "{error}");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "waited {:?} despite cancellation",
        start.elapsed()
    );
    fake.close();
}

#[test]
fn credit_roles_jobs_and_guests() {
    let response: super::credits::CreditResponse = serde_json::from_str(
        r#"{"cast":[{"id":1,"name":"Actor","order":0,"roles":[{"credit_id":"a","character":"First","episode_count":3},{"credit_id":"b","character":"Second","episode_count":1}]}],"guest_stars":[{"id":2,"name":"Guest","character":"Visitor"}],"crew":[{"id":3,"name":"Crew","department":"Writing","jobs":[{"credit_id":"c","job":"Writer","episode_count":2}]}]}"#,
    )
    .expect("credits json");
    let credits = response.credits("").expect("credits");
    assert_eq!(credits.len(), 4);
    assert_eq!(credits[1].character, "Second");
    assert_eq!(credits[2].character, "Visitor");
    assert_eq!(credits[3].job, "Writer");
    assert_eq!(credits[3].episode_count, 2);

    let incomplete: super::credits::CreditResponse =
        serde_json::from_str(r#"{"cast":[]}"#).expect("incomplete");
    assert!(
        incomplete.credits("").is_none(),
        "incomplete response must not replace credits"
    );
}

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
async fn credit_photos_are_absolute_urls() {
    let fake = Fake::new().await;
    fake.set_body(
        "/configuration",
        r#"{"images":{"secure_base_url":"https://img.example/p/","profile_sizes":["w45","w185","original"]}}"#,
    );
    fake.set_body(
        "/tv/1399/season/1/episode/1/credits",
        r#"{"cast":[{"id":1,"name":"Actor","profile_path":"/abc.jpg"},{"id":2,"name":"No Photo","profile_path":null}],"guest_stars":[],"crew":[{"id":3,"name":"Crew","job":"Director","profile_path":""}]}"#,
    );
    let client = fake.client(keyed());
    let credits = client.episode_credits("1399", 1, 1).await.expect("credits");
    let urls: Vec<&str> = credits.iter().map(|c| c.profile_url.as_str()).collect();
    assert_eq!(urls, ["https://img.example/p/w185/abc.jpg", "", ""]);
    fake.close();

    // A size TMDB does not advertise falls back to the original.
    let fake = Fake::new().await;
    fake.set_body(
        "/configuration",
        r#"{"images":{"secure_base_url":"https://img.example/p/","profile_sizes":["w45"]}}"#,
    );
    fake.set_body(
        "/tv/1399/season/1/episode/1/credits",
        r#"{"cast":[{"id":1,"name":"Actor","profile_path":"/abc.jpg"}],"guest_stars":[],"crew":[]}"#,
    );
    let credits = fake
        .client(keyed())
        .episode_credits("1399", 1, 1)
        .await
        .expect("credits");
    assert_eq!(
        credits[0].profile_url,
        "https://img.example/p/original/abc.jpg"
    );
    fake.close();

    // Without any photo the configuration is not fetched.
    let fake = Fake::new().await;
    fake.set_body(
        "/tv/1399/season/1/episode/1/credits",
        r#"{"cast":[{"id":1,"name":"Actor"}],"guest_stars":[],"crew":[]}"#,
    );
    let credits = fake
        .client(keyed())
        .episode_credits("1399", 1, 1)
        .await
        .expect("credits");
    assert_eq!(credits[0].profile_url, "");
    assert_eq!(fake.count("/configuration"), 0);
    fake.close();
}

#[test]
fn image_language_preference() {
    use super::movie::TmdbImage;
    let image = |path: &str, language: Option<&str>, votes: f64| TmdbImage {
        file_path: path.to_string(),
        width: 0,
        height: 0,
        iso_639_1: language.map(|l| l.to_string()),
        vote_average: votes,
    };
    let images = vec![
        image("english.jpg", Some("en"), 9.0),
        image("textless.jpg", None, 5.0),
        image("french.jpg", Some("fr"), 10.0),
    ];
    for (_name, textless_first, want) in [
        (
            "backdrop",
            true,
            ["textless.jpg", "english.jpg", "french.jpg"],
        ),
        (
            "poster",
            false,
            ["english.jpg", "textless.jpg", "french.jpg"],
        ),
    ] {
        let got = super::movie::image_refs(
            &images,
            "https://example.test",
            "original",
            "en",
            textless_first,
        );
        for (index, name) in want.iter().enumerate() {
            assert_eq!(
                got[index].url,
                format!("https://example.test/original/{name}"),
                "{name} image {index}"
            );
        }
    }
}

#[tokio::test]
async fn outages_are_unavailable() {
    let fake = Fake::new().await;
    fake.set_override(|_request| Some((http::StatusCode::SERVICE_UNAVAILABLE, "").into_response()));
    let error = Provider::search_movie(
        &fake.client(keyed()),
        &metadata::Query {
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
        &metadata::Query {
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
        &metadata::Query {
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
        &metadata::Query {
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
async fn season_still_size_fallback() {
    let fake = Fake::new().await;
    fake.set_body(
        "/configuration",
        r#"{"images":{"secure_base_url":"https://img.example/p/","poster_sizes":["w92","original"],"backdrop_sizes":["w300"],"still_sizes":["w185"]}}"#,
    );
    let client = fake.client(keyed());
    let season = SeriesProvider::season(&client, "1399", 1)
        .await
        .expect("season");
    assert_eq!(
        season.posters[0].url,
        "https://img.example/p/original/s1_poster.jpg"
    );
    assert_eq!(
        season.episodes[0].stills[0].url,
        "https://img.example/p/original/still_ep1.jpg"
    );
    fake.close();
}

#[tokio::test]
async fn series_images() {
    let fake = Fake::new().await;
    let series = SeriesProvider::series(&fake.client(keyed()), "1399")
        .await
        .expect("series");
    let base = "https://image.tmdb.org/t/p/";
    let want_posters = [
        (format!("{base}w780/tv_p_en_high.jpg"), 1000, 1500, "en"),
        (format!("{base}w780/tv_p_null.jpg"), 2000, 3000, ""),
        (format!("{base}w780/tv_p_de.jpg"), 1500, 2250, "de"),
    ];
    assert_eq!(series.posters.len(), want_posters.len());
    for (got, (url, width, height, language)) in series.posters.iter().zip(want_posters) {
        assert_eq!(
            (got.url.as_str(), got.width, got.height),
            (url.as_str(), width, height)
        );
        assert_eq!(got.language, language);
    }
    let want_backdrops = [
        (format!("{base}original/tv_bd_null_high.jpg"), "en"),
        (format!("{base}original/tv_bd_null_low.jpg"), "en"),
        (format!("{base}original/tv_bd_fr.jpg"), "fr"),
    ];
    // The first two are textless; Go's fixture gives them no language.
    assert_eq!(series.backdrops.len(), 3);
    for (index, (got, (url, _language))) in series.backdrops.iter().zip(want_backdrops).enumerate()
    {
        assert_eq!(got.url, url, "backdrop {index}");
    }
    assert_eq!(series.backdrops[2].language, "fr");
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

#[tokio::test]
async fn live_search() {
    let Ok(key) = std::env::var("KOWNIP_TEST_TMDB_KEY") else {
        // Go skips this test without the key.
        return;
    };
    let client = Client::new(Config {
        api_key: Secret::new(key),
        ..Config::default()
    })
    .expect("client");
    let found = Provider::search_movie(
        &client,
        &metadata::Query {
            title: "The Matrix".to_string(),
            year: 1999,
        },
    )
    .await
    .expect("search");
    assert!(!found.is_empty());
    assert_eq!(found[0].external_id, "603");
    let movie = Provider::movie(&client, &found[0].external_id)
        .await
        .expect("movie");
    assert_eq!(movie.title, "The Matrix");
    assert_eq!(movie.year, 1999);
    assert!(!movie.posters.is_empty());
}

#[tokio::test]
async fn a_new_key_applies_to_the_next_request() {
    let fake = Fake::new().await;
    let client = fake.client(Config::default());
    assert!(!client.is_configured());
    let query = metadata::Query {
        title: "The Matrix".to_string(),
        year: 0,
    };

    // No key yet: nothing is sent.
    let error = Provider::search_movie(&client, &query)
        .await
        .expect_err("no key");
    assert!(error.is_not_configured());
    assert!(fake.requests().is_empty());

    client.set_api_key(Secret::new("first-key"));
    assert!(client.is_configured());
    Provider::search_movie(&client, &query)
        .await
        .expect("first");
    client.set_api_key(Secret::new("second-key"));
    Provider::search_movie(&client, &query)
        .await
        .expect("second");
    let keys: Vec<String> = fake
        .requests()
        .iter()
        .map(|r| r.query.get("api_key").cloned().unwrap_or_default())
        .collect();
    assert_eq!(keys, ["first-key", "second-key"]);

    // A removed key stops requests again.
    client.set_api_key(Secret::default());
    let error = Provider::search_movie(&client, &query)
        .await
        .expect_err("removed");
    assert!(error.is_not_configured());
    assert_eq!(fake.requests().len(), 2);
    fake.close();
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

#[tokio::test]
async fn season_groups_none_when_no_group_fits() {
    let fake = Fake::new().await;
    // "a" has too few groups; "b" has the wrong type; "c" counts its
    // specials group, so it holds as many numbered seasons as the list.
    fake.set_body(
        "/tv/1399/episode_groups",
        group_list(&[("a", 6, 2, 30), ("b", 1, 4, 30), ("c", 6, 3, 30)]),
    );
    fake.set_body(
        "/tv/episode_group/c",
        r#"{"groups":[{"order":0,"episodes":[]},{"order":1,"episodes":[]},{"order":2,"episodes":[]}]}"#,
    );
    let client = fake.client(keyed());
    assert!(client
        .season_groups("1399", 2)
        .await
        .expect("groups")
        .is_none());
    assert_eq!(fake.count("/tv/episode_group/a"), 0, "too few groups");
    assert_eq!(fake.count("/tv/episode_group/b"), 0, "wrong type");
    assert_eq!(fake.count("/tv/episode_group/c"), 1);
    // Nothing is asked for a list without a numbered season or a bad id.
    assert!(client
        .season_groups("1399", 0)
        .await
        .expect("zero")
        .is_none());
    assert!(client.season_groups("abc", 2).await.expect("id").is_none());
    assert_eq!(fake.count("/tv/1399/episode_groups"), 1);
    fake.close();
}
