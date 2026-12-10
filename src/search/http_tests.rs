//! `internal/catalog/search/http_test.go` and `online_test.go`, ported: the
//! search endpoints driven in process, online search over a fake provider, and
//! the title sweep over the TMDB stand-in.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ::http::Method;
use ::http::StatusCode;
use async_trait::async_trait;
use axum::body::Body;
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::http::Titles;
use super::online::{
    retry_queries, MixedOnlineProvider, Online, OnlinePolicy, OnlineProvider, OnlineResult,
    ProviderError, DEFAULT_ONLINE_POLICY, MAX_RETRIES,
};
use super::tests::{new_env, titles, Env};
use super::*;
use moss_catalog::{
    Library, MovieUpdate, Store, TitleMetadata, KIND_MOVIES, KIND_SHOWS, OWNER_MOVIE, OWNER_SERIES,
};
use moss_platform::api;
use moss_platform::identity;
use moss_platform::timestamp::{Duration, Timestamp, HOUR};
use std::result::Result as StdResult;

/// An [`identity::Access`] that maps user ids to library ids, as Go's `grants`.
#[derive(Default)]
struct Grants {
    map: Mutex<HashMap<String, Vec<String>>>,
}

impl Grants {
    fn set(&self, user: &str, libraries: Option<Vec<String>>) {
        let mut map = self.map.lock().expect("grants");
        match libraries {
            Some(libraries) => map.insert(user.to_string(), libraries),
            None => map.remove(user),
        };
    }
}

#[async_trait]
impl identity::Access for Grants {
    async fn libraries(&self, user_id: &str) -> StdResult<Vec<String>, identity::Error> {
        Ok(self
            .map
            .lock()
            .expect("grants")
            .get(user_id)
            .cloned()
            .unwrap_or_default())
    }
}

/// The HTTP surface the search routes offer, driven in process.
struct HttpEnv {
    env: Env,
    grants: Arc<Grants>,
    router: axum::routing::Router,
}

async fn new_http_env(grants: Arc<Grants>) -> HttpEnv {
    let env = new_env().await;
    let mut out = HttpEnv {
        router: axum::routing::Router::new(),
        env,
        grants,
    };
    out.rebuild(None);
    out
}

impl HttpEnv {
    /// Builds the router over the environment's index, with online search from
    /// `online` when it is set and stored titles from the environment's store.
    fn rebuild(&mut self, online: Option<Arc<Online>>) {
        let mut handler = Handler::new(Arc::clone(&self.env.index))
            .with_access(Some(Arc::clone(&self.grants) as Arc<dyn identity::Access>))
            .with_titles(Arc::clone(&self.env.store) as Arc<dyn Titles>);
        if let Some(online) = online {
            handler = handler.with_online(online);
        }
        let handler = Arc::new(handler);
        let mut mux = api::Mux::new();
        handler.routes(&mut mux);
        self.router = moss_catalog::testing::with_users(mux.router());
    }

    async fn library(&self, name: &str, kind: &str) -> Library {
        self.env.library(name, kind).await
    }

    async fn movie(
        &self,
        library: &Library,
        title: &str,
        year: i64,
        update: MovieUpdate,
    ) -> moss_catalog::Movie {
        self.env.movie(library, title, year, update).await
    }

    async fn series(
        &self,
        library: &Library,
        title: &str,
        year: i64,
        titles: &[&str],
    ) -> (moss_catalog::Series, Vec<moss_catalog::Episode>) {
        self.env.series(library, title, year, titles).await
    }

    async fn title_row(&self, t: TitleMetadata) -> String {
        self.env.title_row(t).await
    }

    async fn link(&self, owner_kind: &str, owner_id: &str, metadata_id: &str) {
        self.env.link(owner_kind, owner_id, metadata_id).await;
    }

    async fn do_request(&self, method: Method, target: &str, user: Option<(&str, bool)>) -> Reply {
        let mut builder = ::http::Request::builder().method(method).uri(target);
        if let Some((name, admin)) = user {
            builder = builder.header("X-User", name);
            if admin {
                builder = builder.header("X-Admin", "1");
            }
        }
        let request = builder.body(Body::empty()).expect("request");
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        Reply {
            status,
            headers,
            body,
        }
    }

    /// A GET that must answer 200 with an `items` array, as Go's `get`.
    async fn get(&self, target: &str, user: Option<(&str, bool)>) -> SearchBody {
        let reply = self.do_request(Method::GET, target, user).await;
        assert_eq!(
            reply.status,
            200,
            "GET {target} = {} {}",
            reply.status,
            reply.text()
        );
        let body = reply.json();
        assert!(
            body.get("items").is_some_and(|items| items.is_array()),
            "GET {target}: items is null"
        );
        SearchBody { body }
    }
}

struct SearchBody {
    body: serde_json::Value,
}

impl SearchBody {
    fn items(&self) -> &Vec<serde_json::Value> {
        self.body["items"].as_array().expect("items")
    }

    fn next_cursor(&self) -> Option<String> {
        self.body["next_cursor"].as_str().map(str::to_string)
    }

    fn len(&self) -> usize {
        self.items().len()
    }
}

struct Reply {
    status: u16,
    headers: ::http::HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }

    fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }
}

const ADMIN: Option<(&str, bool)> = Some(("admin", true));

fn s(value: &str) -> String {
    value.to_string()
}

#[tokio::test]
async fn http_shape() {
    let h = new_http_env(Arc::new(Grants::default())).await;
    let films = h.library("Films", KIND_MOVIES).await;
    let shows = h.library("Shows", KIND_SHOWS).await;
    let movie = h
        .movie(
            &films,
            "Night Watch",
            2004,
            MovieUpdate {
                overview: "A vampire hunter in Moscow.".to_string(),
                ..MovieUpdate::default()
            },
        )
        .await;
    h.env
        .store
        .replace_images(
            OWNER_MOVIE,
            &movie.id,
            moss_catalog::IMAGE_POSTER,
            &[moss_catalog::Image {
                file_path: "p.jpg".to_string(),
                ..moss_catalog::Image::default()
            }],
        )
        .await
        .expect("poster");
    let (series, episodes) = h.series(&shows, "The Wire", 2002, &["The Target"]).await;
    h.env
        .store
        .apply_episode_metadata(
            &episodes[0].id,
            &moss_catalog::EpisodeUpdate {
                title: "The Target".to_string(),
                overview: "A courtroom hearing introduces the detectives.".to_string(),
                ..moss_catalog::EpisodeUpdate::default()
            },
        )
        .await
        .expect("episode metadata");
    h.env
        .store
        .replace_images(
            OWNER_SERIES,
            &series.id,
            moss_catalog::IMAGE_POSTER,
            &[moss_catalog::Image {
                file_path: "s.jpg".to_string(),
                ..moss_catalog::Image::default()
            }],
        )
        .await
        .expect("poster");

    let b = h.get("/api/v1/search?q=night", ADMIN).await;
    assert_eq!(b.len(), 1, "night = {}", b.body);
    assert!(b.next_cursor().is_none(), "night = {}", b.body);
    let got = &b.items()[0];
    assert_eq!(got["kind"], "movie");
    assert_eq!(got["id"], movie.id);
    assert_eq!(got["title"], "Night Watch");
    assert_eq!(got["year"], 2004);
    assert_eq!(got["library_id"], films.id);
    assert_eq!(got["library_name"], "Films");
    assert_eq!(got["subtitle"], "2004 · Films");
    assert_eq!(
        got["poster_url"],
        format!("/images/movies/{}/poster", movie.id)
    );
    assert_eq!(got["tier"], "title_prefix");
    assert_eq!(got["matched"], "title");
    assert!(got.get("snippet").is_none(), "movie hit = {got}");
    assert!(got.get("parent").is_none(), "movie hit = {got}");

    let b = h.get("/api/v1/search?q=vampire", ADMIN).await;
    assert_eq!(b.len(), 1, "vampire = {}", b.body);
    assert_eq!(b.items()[0]["tier"], "other");
    assert_eq!(b.items()[0]["matched"], "overview");
    assert!(!b.items()[0]["snippet"]
        .as_array()
        .unwrap_or(&vec![])
        .is_empty());

    let b = h.get("/api/v1/search?q=courtroom", ADMIN).await;
    assert_eq!(b.len(), 0, "courtroom = {}", b.body);

    let b = h.get("/api/v1/search?q=the%20target", ADMIN).await;
    assert_eq!(b.len(), 1, "the target = {}", b.body);
    let got = &b.items()[0];
    assert_eq!(got["kind"], "episode");
    assert_eq!(got["id"], episodes[0].id);
    assert_eq!(got["parent"]["id"], series.id);
    assert_eq!(got["parent"]["title"], "The Wire");
    assert_eq!(got["season_number"], 1);
    assert_eq!(got["episode_number"], 1);
    assert_eq!(got["subtitle"], "The Wire · S01E01");
    assert_eq!(got["tier"], "exact");
    assert_eq!(
        got["poster_url"],
        format!("/images/series/{}/poster", series.id)
    );

    let b = h.get("/api/v1/search?q=shows", ADMIN).await;
    assert_eq!(b.len(), 1, "shows = {}", b.body);
    assert_eq!(b.items()[0]["kind"], "library");
    assert_eq!(b.items()[0]["id"], shows.id);
    assert_eq!(b.items()[0]["subtitle"], "Library");

    // Kind filters: repeated, comma separated, unknown.
    let cases: Vec<(String, usize)> = vec![
        ("/api/v1/search?q=t&kind=episode".to_string(), 1),
        ("/api/v1/search?q=t&kind=movie,series".to_string(), 1), // The Wire
        ("/api/v1/search?q=t&kind=movie&kind=series".to_string(), 1),
        ("/api/v1/search?q=t&kind=setting".to_string(), 0),
        (
            "/api/v1/search?q=t&kind=setting&kind=episode".to_string(),
            1,
        ),
        (format!("/api/v1/search?q=t&library_id={}", films.id), 0),
        (format!("/api/v1/search?q=night&library_id={}", films.id), 1),
        (format!("/api/v1/search?q=night&library_id={}", shows.id), 0),
        ("/api/v1/search?q=night&library_id=missing".to_string(), 0),
        ("/api/v1/search?q=%22*".to_string(), 0),
        ("/api/v1/search?q=s01e01".to_string(), 1),
        ("/api/v1/search?q=WIRE%20s1e1".to_string(), 1),
    ];
    for (target, want) in cases {
        let got = h.get(&target, ADMIN).await.len();
        assert_eq!(got, want, "GET {target} = {got} hits");
    }
}

#[tokio::test]
async fn http_errors() {
    let h = new_http_env(Arc::new(Grants::default())).await;
    let cases: Vec<(String, &str)> = vec![
        ("/api/v1/search".to_string(), "invalid_query"),
        ("/api/v1/search?q=".to_string(), "invalid_query"),
        ("/api/v1/search?q=%20%20".to_string(), "invalid_query"),
        (
            format!("/api/v1/search?q={}", "a".repeat(201)),
            "invalid_query",
        ),
        ("/api/v1/search?q=a&limit=0".to_string(), "invalid_limit"),
        ("/api/v1/search?q=a&limit=51".to_string(), "invalid_limit"),
        ("/api/v1/search?q=a&limit=x".to_string(), "invalid_limit"),
        (
            "/api/v1/search?q=a&cursor=%%%".to_string(),
            "invalid_query_string",
        ),
        (
            "/api/v1/search?q=a&cursor=bm90LWpzb24".to_string(),
            "invalid_cursor",
        ),
        (
            "/api/v1/search?q=a&cursor=e30".to_string(),
            "invalid_cursor",
        ),
    ];
    for (target, code) in cases {
        let reply = h.do_request(Method::GET, &target, ADMIN).await;
        assert_eq!(reply.status, 400, "GET {target} = {}", reply.text());
        assert_eq!(reply.error_code(), code, "GET {target}");
    }

    // `details` names the field and the rule, never the value.
    let long = format!("/api/v1/search?q={}", "a".repeat(201));
    let detail_cases: Vec<(&str, serde_json::Value)> = vec![
        (
            "/api/v1/search?q=%20",
            serde_json::json!({"field": "q", "expected": "string", "got_kind": "missing"}),
        ),
        (
            &long,
            serde_json::json!({"field": "q", "expected": "string", "got_kind": "too_long", "max": 200}),
        ),
        (
            "/api/v1/search?q=a&limit=0",
            serde_json::json!({"field": "limit", "expected": "integer", "got_kind": "out_of_range", "min": 1, "max": 50}),
        ),
        (
            "/api/v1/search?q=a&limit=x",
            serde_json::json!({"field": "limit", "expected": "integer", "got_kind": "not_a_number", "min": 1, "max": 50}),
        ),
        (
            "/api/v1/search?q=a&cursor=e30",
            serde_json::json!({"field": "cursor", "expected": "cursor", "got_kind": "malformed"}),
        ),
    ];
    for (target, want) in detail_cases {
        let reply = h.do_request(Method::GET, target, ADMIN).await;
        assert_eq!(reply.json()["error"]["details"], want, "GET {target}");
    }
    let target = format!("/api/v1/search?q={}", "é".repeat(200));
    assert_eq!(
        h.do_request(Method::GET, &target, ADMIN).await.status,
        200,
        "200-rune query"
    );
}

/// The handler takes its scope from the signed-in user: administrators see
/// every library, users only their grants, and a request without a user sees
/// nothing.
#[tokio::test]
async fn http_access() {
    let grants = Arc::new(Grants::default());
    let h = new_http_env(Arc::clone(&grants)).await;
    let kids = h.library("Kids", KIND_MOVIES).await;
    let adults = h.library("Adults", KIND_MOVIES).await;
    h.movie(&kids, "Toy Story", 1995, MovieUpdate::default())
        .await;
    h.movie(&adults, "Toy Soldiers", 1991, MovieUpdate::default())
        .await;
    grants.set("kid", Some(vec![kids.id.clone()]));

    let admin = Some(("admin", true));
    let kid = Some(("kid", false));
    let stranger = Some(("stranger", false));
    assert_eq!(
        h.get("/api/v1/search?q=toy", admin).await.len(),
        2,
        "admin hits"
    );
    assert_eq!(
        h.get("/api/v1/search?q=toy", kid).await.len(),
        1,
        "kid hits"
    );
    assert_eq!(
        h.get("/api/v1/search?q=adults", kid).await.len(),
        0,
        "kid sees the hidden library"
    );
    assert_eq!(
        h.get(
            &format!("/api/v1/search?q=toy&library_id={}", adults.id),
            kid
        )
        .await
        .len(),
        0,
        "kid reaches a hidden library through library_id"
    );
    assert_eq!(
        h.get("/api/v1/search?q=toy", stranger).await.len(),
        0,
        "user without grants"
    );
    // Go mounted the handler alone, so its anonymous case answered 200 with no
    // hits; the route carries the server's user gate here, as it does in the
    // real server (`docs/rust-port-notes.md`).
    let anonymous = h
        .do_request(Method::GET, "/api/v1/search?q=toy", None)
        .await;
    assert_eq!(anonymous.status, 401, "anonymous");
    // Revoking the grant hides the hits again.
    grants.set("kid", None);
    assert_eq!(
        h.get("/api/v1/search?q=toy", kid).await.len(),
        0,
        "hits after revoke"
    );

    // Cursors survive the round trip through the API.
    grants.set("kid", Some(vec![kids.id.clone(), adults.id.clone()]));
    let first = h.get("/api/v1/search?q=toy&limit=1", kid).await;
    assert_eq!(first.len(), 1, "first page = {}", first.body);
    let cursor = first.next_cursor().expect("next cursor");
    let second = h
        .get(
            &format!("/api/v1/search?q=toy&limit=1&cursor={cursor}"),
            kid,
        )
        .await;
    assert_eq!(second.len(), 1, "second page = {}", second.body);
    assert_ne!(second.items()[0]["id"], first.items()[0]["id"]);
    assert!(
        second.next_cursor().is_none(),
        "second page = {}",
        second.body
    );
}

// --- online search -----------------------------------------------------------

/// Answers online searches from a fixed list and counts calls.
struct FakeProvider {
    calls: Mutex<i64>,
    error: Mutex<Option<ProviderError>>,
    results: HashMap<String, Vec<OnlineResult>>,
    mixed_results: Option<Vec<(&'static str, OnlineResult)>>,
    /// A kind the provider is not chosen for.
    not_serving: Mutex<Option<String>>,
    /// When set, the provider answers only a query whose every word is in it,
    /// as TMDB does.
    vocabulary: Mutex<Option<Vec<String>>>,
    /// Every query asked, in order.
    queries: Mutex<Vec<String>>,
}

impl FakeProvider {
    fn new(results: &[(&str, Vec<OnlineResult>)]) -> FakeProvider {
        FakeProvider {
            calls: Mutex::new(0),
            mixed_results: None,
            error: Mutex::new(None),
            not_serving: Mutex::new(None),
            vocabulary: Mutex::new(None),
            queries: Mutex::new(Vec::new()),
            results: results
                .iter()
                .map(|(kind, list)| ((*kind).to_string(), list.clone()))
                .collect(),
        }
    }

    fn calls(&self) -> i64 {
        *self.calls.lock().expect("calls")
    }

    fn stop_serving(&self, kind: &str) {
        *self.not_serving.lock().expect("kind") = Some(kind.to_string());
    }

    fn fail(&self, error: Option<ProviderError>) {
        *self.error.lock().expect("error") = error;
    }

    fn answer_only_words_of(&self, title: &str) {
        *self.vocabulary.lock().expect("vocabulary") =
            Some(title.split_whitespace().map(fold).collect());
    }

    fn queries(&self) -> Vec<String> {
        self.queries.lock().expect("queries").clone()
    }
}

#[async_trait]
impl OnlineProvider for FakeProvider {
    fn name(&self) -> &str {
        "tmdb"
    }

    fn serves(&self, kind: &str) -> bool {
        self.not_serving.lock().expect("kind").as_deref() != Some(kind)
    }

    fn as_mixed(&self) -> Option<&dyn MixedOnlineProvider> {
        self.mixed_results.as_ref().map(|_| self as _)
    }

    async fn search(
        &self,
        kind: &str,
        query: &str,
        _year: i64,
    ) -> StdResult<Vec<OnlineResult>, ProviderError> {
        *self.calls.lock().expect("calls") += 1;
        self.queries
            .lock()
            .expect("queries")
            .push(query.to_string());
        if let Some(error) = self.error.lock().expect("error").clone() {
            return Err(error);
        }
        if let Some(words) = self.vocabulary.lock().expect("vocabulary").as_ref() {
            if !query.split_whitespace().all(|w| words.contains(&fold(w))) {
                return Ok(Vec::new());
            }
        }
        Ok(self.results.get(kind).cloned().unwrap_or_default())
    }
}

#[async_trait]
impl MixedOnlineProvider for FakeProvider {
    async fn search_mixed(
        &self,
        _query: &str,
    ) -> StdResult<Vec<(&'static str, OnlineResult)>, ProviderError> {
        *self.calls.lock().expect("calls") += 1;
        Ok(self.mixed_results.clone().expect("mixed results"))
    }
}

fn online_result(provider_id: &str, title: &str, year: i64, popularity: f64) -> OnlineResult {
    OnlineResult {
        provider_id: s(provider_id),
        title: s(title),
        year,
        popularity,
        ..OnlineResult::default()
    }
}

#[tokio::test]
async fn online_mixed_search_preserves_provider_order_and_respects_filters() {
    let mut h = new_http_env(Arc::new(Grants::default())).await;
    let film = online_result("648412", "Silo", 2021, 9.0);
    let series = online_result("125988", "Silo", 2023, 3.0);
    let mut fake = FakeProvider::new(&[
        (KIND_MOVIE, vec![film.clone()]),
        (KIND_SERIES, vec![series.clone()]),
    ]);
    fake.mixed_results = Some(vec![(KIND_SERIES, series), (KIND_MOVIE, film)]);
    let fake = Arc::new(fake);
    h.rebuild(Some(Arc::new(Online::new(
        Arc::clone(&h.env.index),
        Arc::clone(&h.env.store) as Arc<dyn OnlineStore>,
        vec![Arc::clone(&fake) as Arc<dyn OnlineProvider>],
        None,
    ))));

    for query in ["Silo", "silo"] {
        let reply = h
            .do_request(
                Method::GET,
                &format!("/api/v1/search/online?q={query}"),
                Some(("admin", true)),
            )
            .await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        assert_eq!(reply.json()["items"][0]["provider_id"], "125988");
        assert_eq!(reply.json()["items"][0]["kind"], KIND_SERIES);
        assert_eq!(reply.json()["items"][1]["provider_id"], "648412");
    }
    assert_eq!(fake.calls(), 1, "the mixed result was cached");

    let reply = h
        .do_request(
            Method::GET,
            "/api/v1/search/online?q=Silo&kind=movie",
            Some(("admin", true)),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.json()["items"].as_array().unwrap().len(), 1);
    assert_eq!(reply.json()["items"][0]["provider_id"], "648412");
    assert_eq!(fake.calls(), 2);

    let reply = h
        .do_request(
            Method::GET,
            "/api/v1/search/online?q=Silo&year=2021",
            Some(("admin", true)),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.json()["items"][0]["provider_id"], "648412");
    assert_eq!(
        fake.calls(),
        4,
        "explicit year uses both dedicated searches"
    );
}

/// A provider the administrator has not chosen for a kind is not asked for it.
#[tokio::test]
async fn online_search_skips_a_kind_the_provider_is_not_chosen_for() {
    let grants = Arc::new(Grants::default());
    let mut h = new_http_env(Arc::clone(&grants)).await;
    let fake = Arc::new(FakeProvider::new(&[
        (KIND_MOVIE, vec![online_result("1", "Dune", 2021, 1.0)]),
        (
            KIND_SERIES,
            vec![online_result("2", "Dune: Prophecy", 2024, 1.0)],
        ),
    ]));
    fake.stop_serving(KIND_SERIES);
    let online = Arc::new(Online::new(
        Arc::clone(&h.env.index),
        Arc::clone(&h.env.store) as Arc<dyn OnlineStore>,
        vec![Arc::clone(&fake) as Arc<dyn OnlineProvider>],
        Some(Box::new(|| DEFAULT_ONLINE_POLICY)),
    ));
    h.rebuild(Some(online));
    let reply = h
        .do_request(
            Method::GET,
            "/api/v1/search/online?q=dune",
            Some(("admin", true)),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let titles: Vec<String> = reply.json()["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| i["title"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(titles, ["Dune"]);
    assert_eq!(fake.calls(), 1, "only the movie search ran");
}

/// Online search over the real index on both drivers: results are stored as
/// discovery rows, a title a visible library holds comes back as that
/// library's hit, answers are cached, and the policy is enforced.
#[tokio::test]
async fn online_search_store() {
    let grants = Arc::new(Grants::default());
    grants.set("bob", Some(Vec::new()));
    let mut h = new_http_env(Arc::clone(&grants)).await;
    let adults = h.library("Adults", KIND_MOVIES).await;
    let owned = h.movie(&adults, "Dune", 2021, MovieUpdate::default()).await;
    let row = h
        .title_row(TitleMetadata {
            provider_id: s("438631"),
            title: s("Dune"),
            year: 2021,
            ..TitleMetadata::default()
        })
        .await;
    h.link(OWNER_MOVIE, &owned.id, &row).await;

    let fake = Arc::new(FakeProvider::new(&[
        (
            KIND_MOVIE,
            vec![
                online_result("438631", "Dune", 2021, 60.0),
                OnlineResult {
                    provider_id: s("693134"),
                    title: s("Dune: Part Two"),
                    year: 2024,
                    popularity: 70.0,
                    poster_url: s("https://img.example/2.jpg"),
                    ..OnlineResult::default()
                },
            ],
        ),
        (
            KIND_SERIES,
            vec![online_result("90228", "Dune: Prophecy", 2024, 20.0)],
        ),
    ]));
    let policy = Arc::new(Mutex::new(DEFAULT_ONLINE_POLICY));
    let policy_read = Arc::clone(&policy);
    let online = Arc::new(Online::new(
        Arc::clone(&h.env.index),
        Arc::clone(&h.env.store) as Arc<dyn OnlineStore>,
        vec![Arc::clone(&fake) as Arc<dyn OnlineProvider>],
        Some(Box::new(move || {
            policy_read.lock().expect("policy").clone()
        })),
    ));
    h.rebuild(Some(online));

    let admin = ("admin", true);
    let bob = ("bob", false);

    // The admin sees the owned Dune as the library's hit.
    let reply = h
        .do_request(Method::GET, "/api/v1/search/online?q=dune", Some(admin))
        .await;
    let body = reply.json();
    assert_eq!(reply.status, 200, "admin online = {}", reply.text());
    let items = body["items"].as_array().expect("items").clone();
    assert_eq!(items.len(), 3, "admin online = {body}");
    assert_eq!(items[0]["title"], "Dune: Part Two");
    assert_eq!(items[0]["discovery"], true);
    assert_eq!(items[0]["poster_url"], "https://img.example/2.jpg");
    assert_eq!(items[1]["id"], owned.id);
    assert!(items[1].get("discovery").is_none(), "owned = {}", items[1]);
    assert_eq!(items[1]["library_id"], adults.id);
    assert_eq!(fake.calls(), 2, "provider calls (movie and series)");

    // Bob cannot see Adults: the same row is a plain discovery hit, answered
    // from the cache.
    let reply = h
        .do_request(Method::GET, "/api/v1/search/online?q=DUNE", Some(bob))
        .await;
    let body = reply.json();
    let items = body["items"].as_array().expect("items").clone();
    assert_eq!(reply.status, 200, "bob online = {}", reply.text());
    assert_eq!(items.len(), 3, "bob online = {body}");
    assert_eq!(items[1]["id"], row);
    assert_eq!(items[1]["discovery"], true);
    assert!(items[1].get("library_id").is_none(), "bob = {}", items[1]);
    assert_eq!(fake.calls(), 2, "cache missed");
    assert_eq!(body["providers"][0]["cached"], true, "providers = {body}");

    // Type-ahead now finds the stored rows.
    let page = h
        .env
        .index
        .search(&Query {
            text: s("prophecy"),
            scope: Scope {
                all: false,
                libraries: Vec::new(),
            },
            limit: 5,
            ..Query::default()
        })
        .await
        .expect("search");
    assert_eq!(
        page.hits.len(),
        1,
        "type-ahead after online = {:?}",
        page.hits
    );
    assert!(page.hits[0].discovery);

    // Policy: a per-user limit of provider requests, then users switched off.
    *policy.lock().expect("policy") = OnlinePolicy {
        users_allowed: true,
        per_minute: 1,
    };
    let first = h
        .do_request(Method::GET, "/api/v1/search/online?q=heat", Some(bob))
        .await;
    assert_eq!(first.status, 200, "bob first new query = {}", first.text());
    let limited = h
        .do_request(Method::GET, "/api/v1/search/online?q=alien", Some(bob))
        .await;
    assert_eq!(limited.status, 429, "bob over the limit");
    assert!(
        !limited.header("Retry-After").is_empty(),
        "bob over the limit"
    );
    let cached = h
        .do_request(Method::GET, "/api/v1/search/online?q=heat", Some(bob))
        .await;
    assert_eq!(cached.status, 200, "cached query over the limit");
    *policy.lock().expect("policy") = OnlinePolicy {
        users_allowed: false,
        per_minute: 0,
    };
    let disabled = h
        .do_request(Method::GET, "/api/v1/search/online?q=dune", Some(bob))
        .await;
    assert_eq!(disabled.status, 403, "disabled for users");
    let admin_allowed = h
        .do_request(Method::GET, "/api/v1/search/online?q=dune", Some(admin))
        .await;
    assert_eq!(admin_allowed.status, 200, "admin while disabled");

    // Provider failures.
    *policy.lock().expect("policy") = DEFAULT_ONLINE_POLICY;
    fake.fail(Some(ProviderError::Failed("boom".to_string())));
    let failed = h
        .do_request(Method::GET, "/api/v1/search/online?q=fresh", Some(admin))
        .await;
    assert_eq!(failed.status, 502, "provider error");
    fake.fail(Some(ProviderError::NotConfigured));
    let missing = h
        .do_request(Method::GET, "/api/v1/search/online?q=other", Some(admin))
        .await;
    assert_eq!(missing.status, 503, "not configured");
}

const SLIME: &str = "That Time I Got Reincarnated as a Slime";

/// The shorter queries: without filler words first, then without one other
/// word at a time; never empty, never the original, never twice.
#[test]
fn retry_queries_drop_filler_then_one_word() {
    assert_eq!(
        retry_queries("That Time I Was Reincarnated as a Slime"),
        [
            "Time Reincarnated as Slime",
            "That I Was Reincarnated as a Slime",
            "That Time I Was as a Slime",
            "That Time I Was Reincarnated a Slime",
            "That Time I Was Reincarnated as a",
        ]
    );
    assert_eq!(
        retry_queries("dune part two"),
        ["part two", "dune two", "dune part"]
    );
    assert_eq!(retry_queries("the  batman"), ["batman"]);
    assert!(retry_queries("slime").is_empty());
    assert!(retry_queries("the a").is_empty());
    assert!(retry_queries("one two three four five six seven eight nine").is_empty());
}

/// An online search with a fake that answers like TMDB; series only, so each
/// query is one provider call.
async fn slime_env(
    grants: Arc<Grants>,
    policy: Arc<Mutex<OnlinePolicy>>,
) -> (HttpEnv, Arc<FakeProvider>) {
    let mut h = new_http_env(grants).await;
    let fake = Arc::new(FakeProvider::new(&[(
        KIND_SERIES,
        vec![online_result("82684", SLIME, 2018, 70.0)],
    )]));
    fake.answer_only_words_of(SLIME);
    let online = Arc::new(Online::new(
        Arc::clone(&h.env.index),
        Arc::clone(&h.env.store) as Arc<dyn OnlineStore>,
        vec![Arc::clone(&fake) as Arc<dyn OnlineProvider>],
        Some(Box::new(move || policy.lock().expect("policy").clone())),
    ));
    h.rebuild(Some(online));
    (h, fake)
}

fn online_url(q: &str) -> String {
    format!(
        "/api/v1/search/online?kind=series&q={}",
        q.replace(' ', "%20")
    )
}

/// One wrong word finds nothing; the retry without filler words finds the
/// title and names the query it used. A query that finds something is not
/// retried and has no `retried_query`.
#[tokio::test]
async fn online_search_retries_a_query_that_finds_nothing() {
    let policy = Arc::new(Mutex::new(DEFAULT_ONLINE_POLICY));
    let (h, fake) = slime_env(Arc::new(Grants::default()), policy).await;
    let admin = Some(("admin", true));

    let reply = h
        .do_request(
            Method::GET,
            &online_url("That Time I Was Reincarnated as a Slime"),
            admin,
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["items"][0]["title"], SLIME, "{body}");
    assert_eq!(
        body["retried_query"], "Time Reincarnated as Slime",
        "{body}"
    );
    assert_eq!(
        fake.queries(),
        [
            "That Time I Was Reincarnated as a Slime",
            "Time Reincarnated as Slime"
        ]
    );

    let reply = h
        .do_request(Method::GET, &online_url("reincarnated slime"), admin)
        .await;
    let body = reply.json();
    assert_eq!(body["items"][0]["title"], SLIME, "{body}");
    assert!(body.get("retried_query").is_none(), "{body}");
    assert_eq!(fake.calls(), 3, "no retry after a hit");
}

/// A query nothing matches tries at most MAX_RETRIES shorter ones, then
/// answers empty without `retried_query`.
#[tokio::test]
async fn online_search_retries_at_most_max_retries() {
    let policy = Arc::new(Mutex::new(OnlinePolicy {
        users_allowed: true,
        per_minute: 0,
    }));
    let (h, fake) = slime_env(Arc::new(Grants::default()), policy).await;
    let reply = h
        .do_request(
            Method::GET,
            &online_url("grumpy wizard eats seven cold pancakes"),
            Some(("admin", true)),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["items"].as_array().map(Vec::len), Some(0), "{body}");
    assert!(body.get("retried_query").is_none(), "{body}");
    assert_eq!(fake.calls(), 1 + MAX_RETRIES as i64);
}

/// A provider error is reported, not retried.
#[tokio::test]
async fn online_search_does_not_retry_a_provider_error() {
    let policy = Arc::new(Mutex::new(DEFAULT_ONLINE_POLICY));
    let (h, fake) = slime_env(Arc::new(Grants::default()), policy).await;
    fake.fail(Some(ProviderError::Failed("boom".to_string())));
    let reply = h
        .do_request(
            Method::GET,
            &online_url("That Time I Was Reincarnated as a Slime"),
            Some(("admin", true)),
        )
        .await;
    assert_eq!(reply.status, 502, "{}", reply.text());
    assert_eq!(fake.calls(), 1);
}

/// Retries count against the per-user limit; one over the limit ends the
/// retries with the empty answer, not a 429. The next new query is limited.
#[tokio::test]
async fn online_search_retries_count_against_the_rate_limit() {
    let grants = Arc::new(Grants::default());
    grants.set("bob", Some(Vec::new()));
    let policy = Arc::new(Mutex::new(OnlinePolicy {
        users_allowed: true,
        per_minute: 2,
    }));
    let (h, fake) = slime_env(grants, policy).await;
    let bob = Some(("bob", false));
    let reply = h
        .do_request(
            Method::GET,
            &online_url("grumpy wizard eats seven cold pancakes"),
            bob,
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert!(reply.json().get("retried_query").is_none());
    assert_eq!(fake.calls(), 2, "the query and one retry");
    let limited = h.do_request(Method::GET, &online_url("slime"), bob).await;
    assert_eq!(limited.status, 429, "{}", limited.text());
}

// --- the title sweep ---------------------------------------------------------

/// Provider data older than the max age is fetched again when a library holds
/// it and deleted otherwise (TMDB terms, section 1.C).
#[tokio::test]
async fn sweep_titles() {
    let e = new_env().await;
    let stub = moss_mock::tmdb::Server::start(Vec::new()).await;
    let client = crate::metadata::tmdb::new_client("stub", stub.url()).expect("client");
    let dir = tempfile::tempdir().expect("tempdir");
    let service = crate::metadata::Service::new(
        Arc::clone(&e.store) as Arc<dyn crate::metadata::Store>,
        vec![Arc::new(client) as Arc<dyn crate::metadata::Provider>],
        crate::metadata::ServiceConfig {
            data_dir: dir.path().to_string_lossy().into_owned(),
            ..crate::metadata::ServiceConfig::default()
        },
    )
    .expect("service");

    let films = e.library("Films", KIND_MOVIES).await;
    let movie = e.unmatched_movie(&films, "Amelie", 2001).await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let (outcome, error) = service.refresh_movie(&movie.id, &cancel).await;
    assert_eq!(outcome, Some(crate::metadata::Outcome::Matched));
    assert!(
        error.is_none(),
        "refresh movie: {:?}",
        error.map(|e| e.to_string())
    );

    let disc = e
        .title_row(TitleMetadata {
            provider_id: s("693134"),
            title: s("Dune: Part Two"),
            year: 2024,
            ..TitleMetadata::default()
        })
        .await;
    let fresh = e
        .title_row(TitleMetadata {
            provider_id: s("841"),
            title: s("Dune"),
            year: 1984,
            ..TitleMetadata::default()
        })
        .await;
    let old = Timestamp::now().0 - 200 * 24 * HOUR.0;
    e.db.query("UPDATE titles_metadata SET fetched_at = ? WHERE id <> ?")
        .bind(old)
        .bind(fresh.clone())
        .execute(e.db.db())
        .await
        .expect("age rows");

    let result = service
        .sweep_titles(Duration(150 * 24 * HOUR.0), &cancel)
        .await
        .expect("sweep");
    assert_eq!(
        (result.refreshed, result.deleted, result.failed),
        (1, 1, 0),
        "sweep = {result:?}"
    );
    assert!(
        matches!(
            e.store.get_title_metadata(&disc).await,
            Err(moss_catalog::Error::NotFound)
        ),
        "expired discovery row, want deleted"
    );
    e.store
        .get_title_metadata(&fresh)
        .await
        .expect("fresh discovery row");
    let row = e
        .store
        .title_metadata_by_provider("tmdb", "194")
        .await
        .expect("linked row");
    assert!(
        Timestamp::now().0 - row.fetched_at.0 <= HOUR.0,
        "linked row after sweep = {row:?}; want fetched again"
    );
    // The deleted row has left the index too.
    let page = e.search(Query::text("part two")).await;
    assert!(
        page.hits.is_empty(),
        "deleted row still searchable: {:?}",
        page.hits
    );
    // A max age beyond TMDB's limit is capped.
    e.db.query("UPDATE titles_metadata SET fetched_at = ? WHERE id = ?")
        .bind(old)
        .bind(fresh.clone())
        .execute(e.db.db())
        .await
        .expect("age row");
    let result = service
        .sweep_titles(Duration(365 * 24 * HOUR.0), &cancel)
        .await
        .expect("sweep");
    assert_eq!(
        result.deleted, 1,
        "sweep with a year's max age = {result:?}; want the 200-day-old row deleted"
    );
}

// --- metadata refresh --------------------------------------------------------

/// A real metadata refresh against the TMDB stand-in (never the real API): the
/// movie, series, seasons and episodes get `titles_metadata` rows with the
/// provider's aliases, and the aliases are searchable through the library's
/// entries.
#[tokio::test]
async fn metadata_refresh_links_titles() {
    let e = new_env().await;
    let stub = moss_mock::tmdb::Server::start(Vec::new()).await;
    let client = crate::metadata::tmdb::new_client("stub", stub.url()).expect("client");
    let dir = tempfile::tempdir().expect("tempdir");
    let service = crate::metadata::Service::new(
        Arc::clone(&e.store) as Arc<dyn crate::metadata::Store>,
        vec![Arc::new(client) as Arc<dyn crate::metadata::Provider>],
        crate::metadata::ServiceConfig {
            data_dir: dir.path().to_string_lossy().into_owned(),
            ..crate::metadata::ServiceConfig::default()
        },
    )
    .expect("service");
    let cancel = tokio_util::sync::CancellationToken::new();

    let films = e.library("Films", KIND_MOVIES).await;
    let movie = e.unmatched_movie(&films, "Amelie", 2001).await;
    let (outcome, error) = service.refresh_movie(&movie.id, &cancel).await;
    assert_eq!(
        outcome,
        Some(crate::metadata::Outcome::Matched),
        "refresh movie: {:?}",
        error.map(|e| e.to_string())
    );
    let row = e
        .store
        .title_metadata_by_provider("tmdb", "194")
        .await
        .expect("movie row");
    assert!(
        row.title == "Amélie"
            && row.detailed
            && row.aliases.len() == 1
            && !row.poster_url.is_empty(),
        "movie row = {row:?}"
    );
    let links = e.store.title_links(&row.id).await.expect("links");
    assert_eq!(links.len(), 1, "movie links = {links:?}");
    assert_eq!(links[0].owner_id, movie.id);
    // The US alternative title is searchable on the owned entry.
    assert_eq!(
        titles(&e.search(Query::text("montmartre")).await),
        vec!["Amélie"],
        "montmartre"
    );

    let shows = e.library("Shows", KIND_SHOWS).await;
    let mut series = moss_catalog::Series {
        library_id: shows.id.clone(),
        title: s("Breaking Bad"),
        sort_title: s("breaking bad"),
        year: 2008,
        ..moss_catalog::Series::default()
    };
    e.store.create_series(&mut series).await.expect("series");
    let mut season = moss_catalog::Season {
        series_id: series.id.clone(),
        number: 1,
        ..moss_catalog::Season::default()
    };
    e.store.create_season(&mut season).await.expect("season");
    let mut episode = moss_catalog::Episode {
        season_id: season.id.clone(),
        series_id: series.id.clone(),
        number: 2,
        title: String::new(),
        ..moss_catalog::Episode::default()
    };
    e.store.save_episode(&mut episode).await.expect("episode");
    e.file(
        &shows,
        moss_catalog::OWNER_EPISODE,
        &episode.id,
        "Breaking Bad/S01E02.mkv",
    )
    .await;
    let (outcome, error) = service.refresh_series(&series.id, &cancel).await;
    assert_eq!(
        outcome,
        Some(crate::metadata::Outcome::Matched),
        "refresh series: {:?}",
        error.map(|e| e.to_string())
    );
    let series_row = e
        .store
        .title_metadata_by_provider("tmdb", "1396")
        .await
        .expect("series row");
    // The episode links its row in the series' guide.
    let link: String =
        e.db.query("SELECT metadata_id FROM episodes WHERE id = ?")
            .bind(episode.id.clone())
            .fetch_one(e.db.db())
            .await
            .expect("episode")
            .get("metadata_id")
            .expect("episode link");
    let episode_row = e
        .store
        .get_title_metadata(&link)
        .await
        .expect("episode row");
    assert!(
        episode_row.kind == moss_catalog::TITLE_EPISODE
            && episode_row.provider == "tmdb:guide"
            && episode_row.parent_id == series_row.id
            && episode_row.title == "Cat's in the Bag..."
            && episode_row.season_number == 1
            && episode_row.episode_number == 2,
        "episode row = {episode_row:?}"
    );
    e.store
        .title_metadata_by_provider("tmdb", "1396/s1")
        .await
        .expect("season row");
    // The episode now has its title and is searchable; its series row is not
    // a discovery hit, since a visible library holds it.
    let page = e.search(Query::text("cats in the bag")).await;
    assert!(
        page.hits.len() == 1 && page.hits[0].kind == KIND_EPISODE && !page.hits[0].discovery,
        "episode search = {:?}",
        page.hits
    );
    let page = e.search(Query::text("breaking bad")).await;
    assert!(
        page.hits.len() == 1 && !page.hits[0].discovery,
        "series search = {:?}",
        page.hits
    );
}

const _: () = {
    // The store's own helpers the tests above use, so a rename is caught here.
    let _ = StatusCode::OK;
    let _ = std::mem::size_of::<Store>();
};

/// The next page starts right after the last row only if its scores read back
/// bit for bit.
#[test]
fn a_cursor_keeps_its_scores_exactly() {
    for rank in [-3.5092435806613254, -14.463379272480811, -7.0, -1e-7, 0.0] {
        let cursor = Cursor {
            rank,
            popularity_rank: rank,
            kind: KIND_MOVIE.to_string(),
            ref_id: "m1".to_string(),
            ..Cursor::default()
        };
        let back = super::http::decode_cursor(&super::http::encode_cursor(&cursor));
        assert_eq!(back, Some(cursor));
    }
}

/// A cursor from before moss wrote plain `serde_json`: whole scores without a
/// fraction, and `&` as an escape.
#[test]
fn an_old_cursor_still_decodes() {
    use base64::Engine as _;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
        r#"{"g":0,"t":1,"d":0,"w":0,"y":0,"r":-7,"p":0,"s":"fast \u0026 furious","k":"movie","i":"m1"}"#,
    );
    let cursor = super::http::decode_cursor(&raw).expect("cursor");
    assert_eq!(cursor.rank, -7.0);
    assert_eq!(cursor.sort_title, "fast & furious");
}
