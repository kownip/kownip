//! Title search route tests against a fake indexer and SABnzbd.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::store::Store;
use super::*;
use crate::acquisition::clients::model::{ClientSettings, IndexerSettings};
use crate::acquisition::clients::store::Store as AcqStore;
use crate::acquisition::titles::{OutcomeKind, Starter, TitleKind, TitleSearch};
use crate::admin::quality::store::Store as QualityStore;
use crate::catalog::history;
use crate::catalog::{
    Episode, Library, Movie, Season, Series, VideoFile, KIND_MOVIES, KIND_SHOWS, OWNER_EPISODE,
    OWNER_MOVIE, TITLE_MOVIE, TITLE_SERIES,
};
use crate::indexer::Query;
use crate::mock::http::{ok, FakeHttp, Seen};
use crate::platform::db::dbtest;
use crate::platform::identity::{with_user, User};
use crate::platform::secrets::Secret;
use crate::platform::tasks::{JobState, Options, Scheduler, Store as TaskStore};
use crate::release::Profile;
use crate::timestamp::Timestamp;

const ADMIN: Option<bool> = Some(true);
const GIB: u64 = 1 << 30;

const CAPS: &str = r#"<caps><limits max="100"/><searching>
  <search available="yes" supportedParams="q"/>
  <movie-search available="yes" supportedParams="q,imdbid,tmdbid"/>
  <tv-search available="yes" supportedParams="q,tvdbid,season,ep"/>
</searching></caps>"#;

const TEXT_CAPS: &str = r#"<caps><limits max="100"/><searching>
  <search available="yes" supportedParams="q"/>
</searching></caps>"#;

const NZB: &str = r#"<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"></nzb>"#;

/// What the fake indexer lists for every search, and whether it only does
/// text search.
#[derive(Default)]
struct Feed {
    titles: Vec<String>,
    text_only: bool,
}

fn responder(feed: Arc<Mutex<Feed>>) -> impl Fn(&Seen) -> crate::mock::http::Reply {
    move |seen: &Seen| {
        if seen.path.starts_with("/get/") {
            return ok(NZB);
        }
        if seen.path == "/api" && !seen.q("mode").is_empty() {
            return match seen.q("mode") {
                "addfile" | "addurl" => ok(r#"{"status": true, "nzo_ids": ["SABnzbd_nzo_1"]}"#),
                _ => ok("{}"),
            };
        }
        let feed = feed.lock().unwrap();
        if seen.q("t") == "caps" {
            return ok(if feed.text_only { TEXT_CAPS } else { CAPS });
        }
        let host = seen
            .headers
            .get("host")
            .map(|h| h.to_str().unwrap().to_string())
            .unwrap_or_default();
        let items: String = feed
            .titles
            .iter()
            .enumerate()
            .map(|(n, t)| {
                format!(
                    r#"<item><title>{t}</title><guid>g{n}-{t}</guid>
                    <link>http://{host}/get/{n}</link>
                    <newznab:attr name="size" value="{}"/></item>"#,
                    GIB
                )
            })
            .collect();
        ok(format!(
            r#"<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>{items}</channel></rss>"#
        ))
    }
}

fn profile(name: &str, qualities: &[&str], cutoff: usize, upgrades: bool) -> Profile {
    let items: Vec<Value> = qualities
        .iter()
        .map(|q| json!({"qualities": [q], "allowed": true}))
        .collect();
    serde_json::from_value(json!({
        "name": name,
        "items": items,
        "cutoff": cutoff,
        "upgrade_allowed": upgrades,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    }))
    .unwrap()
}

struct Env {
    app: axum::Router,
    catalog: Arc<crate::catalog::Store>,
    search: Arc<TitleSearch>,
    quality: QualityStore,
    acq: AcqStore,
    feed: Arc<Mutex<Feed>>,
    fake: FakeHttp,
    scheduler: Arc<Scheduler>,
    tasks: Arc<TaskStore>,
    db: dbtest::TestDb,
    roots: Vec<tempfile::TempDir>,
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let feed: Arc<Mutex<Feed>> = Arc::default();
    let fake = FakeHttp::start(responder(Arc::clone(&feed))).await;
    let catalog = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let quality = QualityStore::new(db.db().clone());
    // "A" sorts first by name, so it is the fallback profile; "HD" is the
    // one a test makes the library default.
    quality
        .create_profile(
            "pa",
            &profile("A 720p", &["webdl-720p"], 0, false),
            Timestamp::now(),
        )
        .await
        .unwrap();
    quality
        .create_profile(
            "hd",
            &profile("HD", &["webdl-720p", "webdl-1080p"], 1, true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    let acq = AcqStore::new(db.db().clone());
    acq.create_indexer(
        "i1",
        &IndexerSettings {
            name: "Feed".into(),
            kind: "newznab".into(),
            base_url: fake.url(),
            api_path: "/api".into(),
            categories: vec![2000, 5000],
            extra_query: String::new(),
            priority: 25,
            enable_automatic_search: true,
            enable_interactive_search: true,
            minimum_seeders: 1,
            query_limit: None,
            grab_limit: None,
            limit_period: Default::default(),
            search_pages: 1,
            cache_minutes: 0,
            download_client_id: None,
            tags: Vec::new(),
            rss: true,
        },
        &Secret::new("k"),
        Some(true),
        Timestamp::now(),
    )
    .await
    .unwrap();
    acq.create_client(
        "c1",
        &ClientSettings {
            name: "SAB".into(),
            kind: "sabnzbd".into(),
            host: "127.0.0.1".into(),
            port: fake.port,
            use_tls: false,
            url_base: String::new(),
            username: String::new(),
            category: "kownip".into(),
            priority: 1,
            enabled: true,
            remove_completed: true,
            remove_failed: true,
            watch_folder: String::new(),
            completed_folder: String::new(),
            on_demand: false,
            seed_ratio: None,
            seed_minutes: None,
            connections: None,
            verify: None,
            on_unhealthy: None,
            on_import_failure: None,
            redownload_failed: None,
            repair: None,
            tags: Vec::new(),
            fast_start: Default::default(),
        },
        &Secret::new("k"),
        Timestamp::now(),
    )
    .await
    .unwrap();
    let tasks = Arc::new(TaskStore::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(
        Arc::clone(&tasks),
        Options {
            procs: 2,
            ..Options::default()
        },
    ));
    let search = Arc::new(TitleSearch::from_db(
        db.db().clone(),
        crate::acquisition::poll::PollWaker::default(),
    ));
    crate::acquisition::titles::register(&scheduler, &search).unwrap();
    let mut mux = api::Mux::new();
    Handler::new(Store::new(db.db().clone()))
        .with_catalog(Arc::clone(&catalog))
        .with_search(
            Arc::clone(&search),
            Some(Starter::new(Arc::clone(&scheduler))),
        )
        .routes(&mut mux);
    Env {
        app: mux.router(),
        catalog,
        search,
        quality,
        acq,
        feed,
        fake,
        scheduler,
        tasks,
        db,
        roots: Vec::new(),
    }
}

async fn call(
    app: &axum::Router,
    method: Method,
    uri: &str,
    admin: Option<bool>,
) -> (StatusCode, Value) {
    call_with(app, method, uri, admin, "").await
}

async fn call_with(
    app: &axum::Router,
    method: Method,
    uri: &str,
    admin: Option<bool>,
    body: &str,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    if let Some(is_admin) = admin {
        with_user(
            request.extensions_mut(),
            User {
                id: "u1".into(),
                username: "u".into(),
                display_name: "U".into(),
                is_admin,
            },
        );
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

impl Env {
    fn list(&self, titles: &[&str]) {
        self.feed.lock().unwrap().titles = titles.iter().map(|t| t.to_string()).collect();
    }

    /// The searches the indexer saw (not caps, not grabs).
    fn searches(&self) -> Vec<Seen> {
        self.fake
            .seen()
            .into_iter()
            .filter(|s| s.path == "/api" && s.q("mode").is_empty() && s.q("t") != "caps")
            .collect()
    }

    fn grabs_sent(&self) -> usize {
        self.fake
            .seen()
            .into_iter()
            .filter(|s| s.path == "/api" && matches!(s.q("mode"), "addfile" | "addurl"))
            .count()
    }

    async fn exec(&self, sql: &str, args: &[&str]) {
        let mut q = self.db.db().query(sql);
        for a in args {
            q = q.bind(*a);
        }
        q.execute(self.db.db()).await.unwrap();
    }

    async fn library(&mut self, kind: &str) -> Library {
        let root = tempfile::tempdir().unwrap();
        let mut library = Library {
            name: kind.to_string(),
            kind: kind.to_string(),
            root_path: root.path().to_str().unwrap().to_string(),
            ..Library::default()
        };
        self.catalog.create_library(&mut library).await.unwrap();
        self.roots.push(root);
        library
    }

    /// A monitored film with TMDB 603 and IMDb tt0133093.
    async fn movie(&self, library: &Library) -> Movie {
        let mut movie = Movie {
            library_id: library.id.clone(),
            title: "The Movie".into(),
            sort_title: "The Movie".into(),
            year: 2021,
            runtime_s: 7200,
            ..Movie::default()
        };
        self.catalog.create_movie(&mut movie).await.unwrap();
        self.ids(
            TITLE_MOVIE,
            &movie.id,
            &[("tmdb", "603"), ("imdb", "tt0133093")],
        )
        .await;
        self.db
            .db()
            .query("UPDATE movies SET monitored = ? WHERE id = ?")
            .bind(true)
            .bind(movie.id.as_str())
            .execute(self.db.db())
            .await
            .unwrap();
        movie
    }

    async fn ids(&self, kind: &str, id: &str, ids: &[(&str, &str)]) {
        for (provider, value) in ids {
            self.exec(
                "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, ?, ?)",
                &[kind, id, provider, value],
            )
            .await;
        }
    }

    /// A monitored series "Show" (TVDB 81189) whose episodes `(season,
    /// number)` all aired and are monitored, by `"s.e"`.
    async fn series(
        &self,
        library: &Library,
        episodes: &[(i64, i64)],
    ) -> (Series, std::collections::BTreeMap<String, Episode>) {
        let mut series = Series {
            library_id: library.id.clone(),
            title: "Show".into(),
            sort_title: "Show".into(),
            year: 2020,
            ..Series::default()
        };
        self.catalog.create_series(&mut series).await.unwrap();
        self.ids(TITLE_SERIES, &series.id, &[("tvdb", "81189")])
            .await;
        let mut seasons: std::collections::BTreeMap<i64, Season> = Default::default();
        let mut out = std::collections::BTreeMap::new();
        for (s, e) in episodes {
            if !seasons.contains_key(s) {
                let mut season = Season {
                    series_id: series.id.clone(),
                    number: *s,
                    ..Season::default()
                };
                self.catalog.create_season(&mut season).await.unwrap();
                seasons.insert(*s, season);
            }
            let mut episode = Episode {
                season_id: seasons[s].id.clone(),
                series_id: series.id.clone(),
                number: *e,
                absolute_number: (*s - 1) * 10 + *e,
                title: format!("E{e}"),
                air_date: "2020-01-01".into(),
                runtime_s: 1500,
                ..Episode::default()
            };
            self.catalog.save_episode(&mut episode).await.unwrap();
            out.insert(format!("{s}.{e}"), episode);
        }
        for table in ["series", "seasons", "episodes"] {
            let column = if table == "series" { "id" } else { "series_id" };
            self.db
                .db()
                .query(&format!(
                    "UPDATE {table} SET monitored = ? WHERE {column} = ?"
                ))
                .bind(true)
                .bind(series.id.as_str())
                .execute(self.db.db())
                .await
                .unwrap();
        }
        (series, out)
    }

    async fn file(&self, library: &Library, owner_kind: &str, owner_id: &str, rel: &str) {
        let mut file = VideoFile {
            owner_kind: owner_kind.to_string(),
            owner_id: owner_id.to_string(),
            library_id: library.id.clone(),
            rel_path: rel.to_string(),
            size: 100,
            mtime: Timestamp(1_000),
            version: "v1".to_string(),
            ..VideoFile::default()
        };
        self.catalog
            .save_video_file(&mut file, &mut [])
            .await
            .unwrap();
    }

    async fn history(&self, kind: &str, id: &str) -> Vec<history::Record> {
        history::page(self.db.db(), kind, id, None, None, 100)
            .await
            .unwrap()
    }

    async fn searched_at(&self, table: &str, id: &str) -> Option<i64> {
        self.db
            .db()
            .query(&format!("SELECT searched_at FROM {table} WHERE id = ?"))
            .bind(id)
            .fetch_one(self.db.db())
            .await
            .unwrap()
            .get("searched_at")
            .unwrap()
    }
}

fn noop(_: &crate::acquisition::titles::JobResult) {}

// --- episode search: the three outcomes ------------------------------------

#[tokio::test]
async fn an_episode_search_grabs_the_best_release_and_writes_automatic_history() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    env.acq.set_library_profile(&shows.id, "hd").await.unwrap();
    let (series, eps) = env.series(&shows, &[(1, 1), (1, 2)]).await;
    env.list(&[
        "Show.S01E02.1080p.WEB-DL.H.264-OTHER",
        "Show.S01E01.720p.WEB-DL.H.264-LOW",
        "Show.S01E01.1080p.WEB-DL.H.264-BEST",
    ]);
    let e1 = &eps["1.1"];
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/episodes/{}/search", e1.id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "grabbed");
    assert_eq!(
        body["grab"]["release_title"],
        "Show.S01E01.1080p.WEB-DL.H.264-BEST"
    );
    assert_eq!(body["grab"]["target"]["episodes"][0]["number"], 1);
    // The grab names the library rows it was started from.
    assert_eq!(body["grab"]["target"]["title_id"], series.id.as_str());
    assert_eq!(body["grab"]["target"]["episodes"][0]["id"], e1.id.as_str());
    // And keeps what the release was grabbed with.
    assert_eq!(body["grab"]["custom_formats"], json!([]));
    // The names say no language.
    assert_eq!(body["grab"]["languages"], json!([]));
    assert_eq!(body["releases_found"], 3);
    assert_eq!(env.grabs_sent(), 1);
    assert!(env.searched_at("episodes", &e1.id).await.is_some());
    assert!(env.searched_at("episodes", &eps["1.2"].id).await.is_none());
    let rows = env.history(TITLE_SERIES, &series.id).await;
    let grabbed: Vec<_> = rows
        .iter()
        .filter(|r| r.event == history::event::GRABBED)
        .collect();
    assert_eq!(grabbed.len(), 1, "{rows:?}");
    assert_eq!(
        grabbed[0].data.get("manual"),
        None,
        "automatic: no manual flag"
    );
}

#[tokio::test]
async fn an_episode_search_ignores_the_monitored_flag() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    let (series, eps) = env.series(&shows, &[(1, 1)]).await;
    env.exec(
        "UPDATE series SET monitored = FALSE WHERE id = ?",
        &[&series.id],
    )
    .await;
    env.list(&["Show.S01E01.720p.WEB-DL.H.264-GRP"]);
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/episodes/{}/search", eps["1.1"].id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "grabbed");
}

#[tokio::test]
async fn an_episode_search_with_nothing_accepted_lists_the_top_reasons() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    let (_, eps) = env.series(&shows, &[(1, 1)]).await;
    // The fallback profile ("A 720p") allows only WEB-DL 720p.
    env.list(&[
        "Show.S01E01.1080p.WEB-DL.H.264-A",
        "Show.S01E01.1080p.WEB-DL.H.264-B",
        "Show.S01E01.2160p.WEB-DL.H.264-C",
        "Show.S01E02.720p.WEB-DL.H.264-D",
    ]);
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/episodes/{}/search", eps["1.1"].id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "nothing_accepted");
    assert!(body.get("grab").is_none());
    let reasons = body["reasons"].as_array().unwrap();
    assert!(reasons.len() <= 5);
    assert_eq!(reasons[0]["count"], 2, "{reasons:?}");
    assert!(
        reasons[0]["text"].as_str().unwrap().contains("A 720p"),
        "the profile in effect judged it: {reasons:?}"
    );
    assert!(
        reasons
            .iter()
            .any(|r| r["code"] == "wrong_item" && r["count"] == 1),
        "{reasons:?}"
    );
    assert_eq!(env.grabs_sent(), 0);
    assert!(env.searched_at("episodes", &eps["1.1"].id).await.is_some());
}

#[tokio::test]
async fn an_episode_search_with_no_results_says_so() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    let (_, eps) = env.series(&shows, &[(1, 1)]).await;
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/episodes/{}/search", eps["1.1"].id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "no_results");
    assert_eq!(body["indexers_asked"], 1);
    assert_eq!(body["reasons"], json!([]));
}

// --- filled input --------------------------------------------------------

#[tokio::test]
async fn the_episode_input_carries_ids_runtime_and_the_profile_in_effect() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    let (series, eps) = env.series(&shows, &[(2, 3)]).await;
    env.ids(
        TITLE_SERIES,
        &series.id,
        &[("tmdb", "1399"), ("imdb", "tt0944947")],
    )
    .await;
    // No profile anywhere: the first by name.
    let input = env.search.episode_input(&eps["2.3"].id).await.unwrap();
    assert_eq!(input.profile_id, "pa");
    // The library default wins over the first by name.
    env.acq.set_library_profile(&shows.id, "hd").await.unwrap();
    let input = env.search.episode_input(&eps["2.3"].id).await.unwrap();
    assert_eq!(input.profile_id, "hd");
    // The title's own profile wins over the library default.
    env.exec(
        "UPDATE series SET profile_id = 'pa' WHERE id = ?",
        &[&series.id],
    )
    .await;
    let input = env.search.episode_input(&eps["2.3"].id).await.unwrap();
    assert_eq!(input.profile_id, "pa");
    assert!(!input.anime);
    assert!(input.interactive);
    assert_eq!(input.runtime_minutes, Some(25.0));
    assert_eq!(
        input.query,
        Query::Episode {
            title: "Show".into(),
            tvdb_id: Some(81189),
            tmdb_id: Some(1399),
            imdb_id: Some("tt0944947".into()),
            season: Some(2),
            episode: Some(3),
            absolute: None,
        }
    );
}

#[tokio::test]
async fn an_anime_episode_input_sends_the_absolute_number() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    let (series, eps) = env.series(&shows, &[(1, 5)]).await;
    env.exec(
        "UPDATE series SET series_type = 'anime' WHERE id = ?",
        &[&series.id],
    )
    .await;
    let input = env.search.episode_input(&eps["1.5"].id).await.unwrap();
    assert!(input.anime);
    assert!(matches!(
        input.query,
        Query::Episode {
            absolute: Some(5),
            ..
        }
    ));
    // A text-only indexer gets "Show 05".
    env.feed.lock().unwrap().text_only = true;
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/episodes/{}/release-search", eps["1.5"].id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let searches = env.searches();
    assert_eq!(searches.len(), 1);
    assert_eq!(searches[0].q("q"), "Show 05");
}

#[tokio::test]
async fn the_movie_input_carries_the_film_ids() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    let movie = env.movie(&films).await;
    let input = env.search.movie_input(&movie.id).await.unwrap();
    assert_eq!(input.runtime_minutes, Some(120.0));
    assert_eq!(
        input.query,
        Query::Movie {
            title: "The Movie".into(),
            year: Some(2021),
            imdb_id: Some("tt0133093".into()),
            tmdb_id: Some(603),
        }
    );
}

// --- release search routes -------------------------------------------------

#[tokio::test]
async fn the_release_search_routes_answer_the_release_search_result() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    let films = env.library(KIND_MOVIES).await;
    let (_, eps) = env.series(&shows, &[(1, 2)]).await;
    let movie = env.movie(&films).await;
    env.list(&["Show.S01E02.720p.WEB-DL.H.264-GRP"]);
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/episodes/{}/release-search", eps["1.2"].id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["indexers_asked"], 1);
    assert_eq!(body["releases"].as_array().unwrap().len(), 1);
    for key in ["indexer_errors", "indexers_skipped", "indexers_cached"] {
        assert!(body[key].is_array(), "{key}: {body}");
    }
    let seen = env.searches();
    assert_eq!(seen[0].q("t"), "tvsearch");
    assert_eq!(seen[0].q("tvdbid"), "81189");
    assert_eq!((seen[0].q("season"), seen[0].q("ep")), ("1", "2"));

    env.list(&["The.Movie.2021.720p.WEB-DL.H.264-GRP"]);
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/movies/{}/release-search", movie.id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["releases"].as_array().unwrap().len(), 1);
    let seen = env.searches();
    let last = seen.last().unwrap();
    assert_eq!(last.q("t"), "movie");
    assert_eq!(last.q("imdbid"), "0133093");
    assert_eq!(env.grabs_sent(), 0, "a release search grabs nothing");
}

#[tokio::test]
async fn a_release_search_refresh_asks_the_indexer_again() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    let movie = env.movie(&films).await;
    let mut settings = env.acq.get_indexer("i1").await.unwrap().row.settings;
    settings.cache_minutes = 30;
    env.acq
        .update_indexer("i1", &settings, None, Some(true), Timestamp::now())
        .await
        .unwrap();
    env.list(&["The.Movie.2021.720p.WEB-DL.H.264-GRP"]);
    let uri = format!("/api/v1/admin/movies/{}/release-search", movie.id);
    let (status, body) = call(&env.app, Method::POST, &uri, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(env.searches().len(), 1);

    // No body (and an empty object): the cached answer is used.
    let (status, body) = call(&env.app, Method::POST, &uri, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["indexers_cached"].as_array().unwrap().len(),
        1,
        "{body}"
    );
    let (status, body) = call_with(&env.app, Method::POST, &uri, ADMIN, "{}").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(env.searches().len(), 1, "inside the cache window");

    // refresh: true asks every indexer again.
    let (status, body) =
        call_with(&env.app, Method::POST, &uri, ADMIN, r#"{"refresh":true}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["indexers_asked"], 1, "{body}");
    assert_eq!(env.searches().len(), 2);

    // The episode route takes the same body.
    let shows = env.library(KIND_SHOWS).await;
    let (_, eps) = env.series(&shows, &[(1, 2)]).await;
    let uri = format!("/api/v1/admin/episodes/{}/release-search", eps["1.2"].id);
    call(&env.app, Method::POST, &uri, ADMIN).await;
    let before = env.searches().len();
    call_with(&env.app, Method::POST, &uri, ADMIN, r#"{"refresh":true}"#).await;
    assert_eq!(env.searches().len(), before + 1);

    // An unknown field or a wrong type is refused.
    for bad in [r#"{"refresh":true,"x":1}"#, r#"{"refresh":"yes"}"#] {
        let (status, body) = call_with(&env.app, Method::POST, &uri, ADMIN, bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
}

// --- the job ---------------------------------------------------------------

#[tokio::test]
async fn a_series_search_tries_a_season_pack_first() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    env.acq.set_library_profile(&shows.id, "hd").await.unwrap();
    let (series, eps) = env
        .series(&shows, &[(1, 1), (1, 2), (1, 3), (2, 1), (2, 2)])
        .await;
    env.list(&[
        "Show.S01.1080p.WEB-DL.H.264-PACK",
        "Show.S01E01.1080p.WEB-DL.H.264-ONE",
        "Show.S02E01.1080p.WEB-DL.H.264-TWO",
    ]);
    let result = env
        .search
        .search_title(TitleKind::Series, &series.id, &noop)
        .await
        .unwrap();
    assert_eq!(result.wanted, 5);
    assert_eq!(result.grabbed, 4, "{result:?}");
    assert_eq!(result.nothing_found, 1, "{result:?}");
    assert_eq!(result.failed, 0);
    let kinds: Vec<(&str, OutcomeKind)> = result
        .searches
        .iter()
        .map(|s| (s.kind, s.outcome))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("season", OutcomeKind::Grabbed),
            ("episode", OutcomeKind::Grabbed),
            ("episode", OutcomeKind::NothingAccepted),
        ]
    );
    assert_eq!(
        result.searches[0].release_title.as_deref(),
        Some("Show.S01.1080p.WEB-DL.H.264-PACK")
    );
    // One pack search for season 1, then one per season 2 episode; no
    // season 1 episode searches.
    let seen: Vec<(String, String)> = env
        .searches()
        .iter()
        .map(|s| (s.q("season").to_string(), s.q("ep").to_string()))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("1".into(), String::new()),
            ("2".into(), "1".into()),
            ("2".into(), "2".into()),
        ]
    );
    for ep in eps.values() {
        assert!(env.searched_at("episodes", &ep.id).await.is_some());
    }
    assert_eq!(env.grabs_sent(), 2);
}

#[tokio::test]
async fn a_series_search_skips_unmonitored_unaired_and_present_episodes() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    env.acq.set_library_profile(&shows.id, "hd").await.unwrap();
    let (series, eps) = env.series(&shows, &[(1, 1), (1, 2), (1, 3), (1, 4)]).await;
    env.exec(
        "UPDATE episodes SET monitored = FALSE WHERE id = ?",
        &[&eps["1.1"].id],
    )
    .await;
    env.exec(
        "UPDATE episodes SET air_date = '2999-01-01' WHERE id = ?",
        &[&eps["1.2"].id],
    )
    .await;
    // A file at the cutoff (WEB-DL 1080p): nothing to upgrade.
    env.file(
        &shows,
        OWNER_EPISODE,
        &eps["1.3"].id,
        "Show.S01E03.1080p.WEB-DL-HAVE.mkv",
    )
    .await;
    let result = env
        .search
        .search_title(TitleKind::Series, &series.id, &noop)
        .await
        .unwrap();
    assert_eq!(result.wanted, 1, "{result:?}");
    assert_eq!(result.searches.len(), 1);
    assert_eq!(
        result.searches[0].id.as_deref(),
        Some(eps["1.4"].id.as_str())
    );
    assert_eq!(result.searches[0].outcome, OutcomeKind::NoResults);
    assert_eq!(result.nothing_found, 1);
}

#[tokio::test]
async fn a_file_below_the_cutoff_is_searched_only_when_upgrades_are_allowed() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    env.acq.set_library_profile(&shows.id, "hd").await.unwrap();
    let (series, eps) = env.series(&shows, &[(1, 1)]).await;
    env.file(
        &shows,
        OWNER_EPISODE,
        &eps["1.1"].id,
        "Show.S01E01.720p.WEB-DL-HAVE.mkv",
    )
    .await;
    env.list(&[
        "Show.S01E01.720p.WEB-DL.H.264-SAME",
        "Show.S01E01.1080p.WEB-DL.H.264-BETTER",
    ]);
    // HD allows upgrades and its cutoff is WEB-DL 1080p.
    let result = env
        .search
        .search_title(TitleKind::Series, &series.id, &noop)
        .await
        .unwrap();
    assert_eq!((result.wanted, result.grabbed), (1, 1), "{result:?}");
    assert_eq!(
        result.searches[0].release_title.as_deref(),
        Some("Show.S01E01.1080p.WEB-DL.H.264-BETTER")
    );
    // The same profile with upgrades off: not wanted.
    let mut hd = env.quality.get_profile("hd").await.unwrap();
    hd.profile.upgrade_allowed = false;
    env.quality
        .update_profile("hd", &hd.profile, Timestamp::now())
        .await
        .unwrap();
    let result = env
        .search
        .search_title(TitleKind::Series, &series.id, &noop)
        .await
        .unwrap();
    assert_eq!(result.wanted, 0, "{result:?}");
}

#[tokio::test]
async fn an_upgrade_grab_must_beat_the_file() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    env.acq.set_library_profile(&shows.id, "hd").await.unwrap();
    let (series, eps) = env.series(&shows, &[(1, 1)]).await;
    env.file(
        &shows,
        OWNER_EPISODE,
        &eps["1.1"].id,
        "Show.S01E01.720p.WEB-DL-HAVE.mkv",
    )
    .await;
    env.list(&["Show.S01E01.720p.WEB-DL.H.264-SAME"]);
    let result = env
        .search
        .search_title(TitleKind::Series, &series.id, &noop)
        .await
        .unwrap();
    assert_eq!(result.wanted, 1);
    assert_eq!(result.searches[0].outcome, OutcomeKind::NothingAccepted);
    assert_eq!(env.grabs_sent(), 0);
}

#[tokio::test]
async fn a_movie_search_job_runs_and_records_the_result() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    env.acq.set_library_profile(&films.id, "hd").await.unwrap();
    let movie = env.movie(&films).await;
    env.list(&["The.Movie.2021.1080p.WEB-DL.H.264-GRP"]);
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/movies/{}/search", movie.id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["kind"], "title-search");
    assert_eq!(body["subject"], "The Movie (2021)");
    assert_eq!(body["promoted"], false);
    let job_id = body["id"].as_str().unwrap().to_string();
    let token = tokio_util::sync::CancellationToken::new();
    let run = {
        let scheduler = Arc::clone(&env.scheduler);
        let token = token.clone();
        tokio::spawn(async move { scheduler.run(token).await })
    };
    let mut job = env.tasks.get_job(&job_id).await.unwrap();
    for _ in 0..200 {
        if matches!(job.state, JobState::Completed | JobState::Failed) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        job = env.tasks.get_job(&job_id).await.unwrap();
    }
    token.cancel();
    let _ = run.await;
    assert_eq!(job.state, JobState::Completed, "{}", job.error);
    assert_eq!(job.subject.as_deref(), Some("The Movie (2021)"));
    let result: Value = serde_json::from_str(job.result.as_ref().unwrap().get()).unwrap();
    assert_eq!(result["wanted"], 1);
    assert_eq!(result["grabbed"], 1);
    assert_eq!(result["nothing_found"], 0);
    assert_eq!(result["searches"][0]["kind"], "movie");
    assert_eq!(result["searches"][0]["outcome"], "grabbed");
    assert!(env.searched_at("movies", &movie.id).await.is_some());
    let rows = env.history(TITLE_MOVIE, &movie.id).await;
    let grabbed: Vec<_> = rows
        .iter()
        .filter(|r| r.event == history::event::GRABBED)
        .collect();
    assert_eq!(grabbed.len(), 1, "{rows:?}");
    assert_eq!(grabbed[0].data.get("manual"), None);
}

#[tokio::test]
async fn a_series_search_job_is_named_by_the_series_alone() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    env.acq.set_library_profile(&shows.id, "hd").await.unwrap();
    let (series, _) = env.series(&shows, &[(1, 1)]).await;
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/series/{}/search", series.id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["subject"], series.title.as_str());
    let job = env
        .tasks
        .get_job(body["id"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(job.subject.as_deref(), Some(series.title.as_str()));
}

#[tokio::test]
async fn a_film_search_ignores_the_monitored_flag() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    env.acq.set_library_profile(&films.id, "hd").await.unwrap();
    let movie = env.movie(&films).await;
    env.exec(
        "UPDATE movies SET monitored = FALSE WHERE id = ?",
        &[&movie.id],
    )
    .await;
    env.list(&["The.Movie.2021.1080p.WEB-DL.H.264-GRP"]);
    let result = env
        .search
        .search_title(TitleKind::Movie, &movie.id, &noop)
        .await
        .unwrap();
    assert_eq!((result.wanted, result.grabbed), (1, 1), "{result:?}");
    assert!(env.searched_at("movies", &movie.id).await.is_some());
}

#[tokio::test]
async fn a_film_at_the_cutoff_with_upgrades_off_ends_with_nothing_accepted() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    env.acq.set_library_profile(&films.id, "hd").await.unwrap();
    let mut hd = env.quality.get_profile("hd").await.unwrap();
    hd.profile.upgrade_allowed = false;
    env.quality
        .update_profile("hd", &hd.profile, Timestamp::now())
        .await
        .unwrap();
    let movie = env.movie(&films).await;
    env.file(
        &films,
        OWNER_MOVIE,
        &movie.id,
        "The.Movie.2021.1080p.WEB-DL-HAVE.mkv",
    )
    .await;
    env.list(&["The.Movie.2021.1080p.WEB-DL.H.264-BETTER"]);
    let result = env
        .search
        .search_title(TitleKind::Movie, &movie.id, &noop)
        .await
        .unwrap();
    assert_eq!(result.wanted, 1, "a film is searched by hand");
    assert_eq!(result.searches[0].outcome, OutcomeKind::NothingAccepted);
    assert_eq!(result.nothing_found, 1);
    assert_eq!(env.grabs_sent(), 0);
}

#[tokio::test]
async fn the_release_search_routes_show_upgrade_refusals_for_a_held_file() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    env.acq.set_library_profile(&shows.id, "hd").await.unwrap();
    let (_, eps) = env.series(&shows, &[(1, 1)]).await;
    env.file(
        &shows,
        OWNER_EPISODE,
        &eps["1.1"].id,
        "Show.S01E01.1080p.WEB-DL-HAVE.mkv",
    )
    .await;
    env.list(&["Show.S01E01.1080p.WEB-DL.H.264-SAME"]);
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/episodes/{}/release-search", eps["1.1"].id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let release = &body["releases"][0];
    assert_eq!(release["accepted"], false, "{body}");
    assert!(
        !release["rejections"].as_array().unwrap().is_empty(),
        "{body}"
    );
}

// --- manual grabs, errors, access -------------------------------------------

#[tokio::test]
async fn a_grab_through_post_admin_grabs_writes_manual_history() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    let movie = env.movie(&films).await;
    let mut mux = api::Mux::new();
    crate::admin::acquisition::Handler::new(
        env.acq.clone(),
        env.quality.clone(),
        crate::acquisition::poll::PollWaker::default(),
    )
    .routes(&mut mux);
    let app = mux.router();
    let body = json!({
        "indexer_id": "i1",
        "title": "The.Movie.2021.1080p.WEB-DL.H.264-GRP",
        "guid": "g-manual",
        "protocol": "usenet",
        "download_url": format!("{}/get/0", env.fake.url()),
        "target": {"kind": "movie", "library_id": films.id, "title": "The Movie", "year": 2021, "tmdb_id": 603},
    });
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/admin/grabs")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    with_user(
        request.extensions_mut(),
        User {
            id: "u1".into(),
            username: "u".into(),
            display_name: "U".into(),
            is_admin: true,
        },
    );
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let rows = env.history(TITLE_MOVIE, &movie.id).await;
    let grabbed: Vec<_> = rows
        .iter()
        .filter(|r| r.event == history::event::GRABBED)
        .collect();
    assert_eq!(grabbed.len(), 1, "{rows:?}");
    assert_eq!(grabbed[0].data["manual"], json!(true));
}

#[tokio::test]
async fn unknown_titles_are_404_and_non_admins_get_403() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    let movie = env.movie(&films).await;
    for uri in [
        "/api/v1/admin/series/nope/search",
        "/api/v1/admin/movies/nope/search",
        "/api/v1/admin/episodes/nope/search",
        "/api/v1/admin/episodes/nope/release-search",
        "/api/v1/admin/movies/nope/release-search",
    ] {
        let (status, body) = call(&env.app, Method::POST, uri, ADMIN).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
        assert_eq!(body["error"]["code"], "not_found", "{uri}");
    }
    for uri in [
        format!("/api/v1/admin/movies/{}/search", movie.id),
        format!("/api/v1/admin/movies/{}/release-search", movie.id),
        "/api/v1/admin/episodes/x/search".to_string(),
    ] {
        let (status, _) = call(&env.app, Method::POST, &uri, Some(false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
}

#[tokio::test]
async fn the_job_routes_answer_409_with_no_profile() {
    let mut env = env().await;
    env.exec("DELETE FROM quality_profiles", &[]).await;
    let films = env.library(KIND_MOVIES).await;
    let shows = env.library(KIND_SHOWS).await;
    let movie = env.movie(&films).await;
    let (series, _) = env.series(&shows, &[(1, 1)]).await;
    for uri in [
        format!("/api/v1/admin/movies/{}/search", movie.id),
        format!("/api/v1/admin/series/{}/search", series.id),
    ] {
        let (status, body) = call(&env.app, Method::POST, &uri, ADMIN).await;
        assert_eq!(status, StatusCode::CONFLICT, "{uri}: {body}");
        assert_eq!(body["error"]["code"], "no_profile", "{uri}");
    }
}

#[tokio::test]
async fn no_profile_at_all_is_409() {
    let mut env = env().await;
    env.exec("DELETE FROM quality_profiles", &[]).await;
    let films = env.library(KIND_MOVIES).await;
    let movie = env.movie(&films).await;
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/movies/{}/release-search", movie.id),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "no_profile");
}

#[tokio::test]
async fn the_job_routes_need_a_scheduler() {
    let env = env().await;
    let mut mux = api::Mux::new();
    Handler::new(Store::new(env.db.db().clone()))
        .with_search(Arc::clone(&env.search), None)
        .routes(&mut mux);
    let (status, body) = call(
        &mux.router(),
        Method::POST,
        "/api/v1/admin/series/x/search",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{body}");
}

// --- tags (T5) ---------------------------------------------------------------

impl Env {
    async fn tag_indexer(&self, tags: &[&str]) {
        let mut s = self.acq.get_indexer("i1").await.unwrap().row.settings;
        s.tags = tags.iter().map(|t| t.to_string()).collect();
        self.acq
            .update_indexer("i1", &s, None, Some(true), Timestamp::now())
            .await
            .unwrap();
    }

    async fn tag_client(&self, id: &str, tags: &[&str]) {
        let mut s = self.acq.get_client(id).await.unwrap().settings;
        s.tags = tags.iter().map(|t| t.to_string()).collect();
        self.acq
            .update_client(id, &s, None, Timestamp::now())
            .await
            .unwrap();
    }

    /// A second SABnzbd client `c2` named "SAB 2", after `c1` by priority.
    async fn second_client(&self) {
        let mut s = self.acq.get_client("c1").await.unwrap().settings;
        s.name = "SAB 2".into();
        s.priority = 2;
        self.acq
            .create_client("c2", &s, &Secret::new("k"), Timestamp::now())
            .await
            .unwrap();
    }

    async fn tag_title(&self, kind: &str, id: &str, tag: &str) {
        self.exec(
            "INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES (?, ?, ?, 1)",
            &[kind, id, tag],
        )
        .await;
    }
}

#[tokio::test]
async fn a_title_search_skips_an_indexer_whose_tags_do_not_match() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    let (series, eps) = env.series(&shows, &[(1, 1)]).await;
    env.list(&["Show.S01E01.720p.WEB-DL.H.264-GRP"]);
    env.tag_indexer(&["anime"]).await;
    let search = format!("/api/v1/admin/episodes/{}/search", eps["1.1"].id);
    let release_search = format!("/api/v1/admin/episodes/{}/release-search", eps["1.1"].id);

    // An untagged title skips a tagged indexer.
    let (status, body) = call(&env.app, Method::POST, &search, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "no_results");
    assert_eq!(body["indexers_asked"], 0);
    let (status, body) = call(&env.app, Method::POST, &release_search, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["indexers_asked"], 0, "{body}");

    // A tag the indexer does not have changes nothing.
    env.tag_title(TITLE_SERIES, &series.id, "kids").await;
    let (_, body) = call(&env.app, Method::POST, &search, ADMIN).await;
    assert_eq!(body["indexers_asked"], 0, "{body}");
    assert!(env.searches().is_empty(), "the indexer was never asked");

    // A shared tag lets the indexer in.
    env.tag_title(TITLE_SERIES, &series.id, "anime").await;
    let (status, body) = call(&env.app, Method::POST, &release_search, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["indexers_asked"], 1, "{body}");
    let (_, body) = call(&env.app, Method::POST, &search, ADMIN).await;
    assert_eq!(body["outcome"], "grabbed", "{body}");
    assert_eq!(env.searches().len(), 2);

    // A search made for no title still asks every indexer.
    let mut mux = api::Mux::new();
    crate::admin::acquisition::Handler::new(
        env.acq.clone(),
        env.quality.clone(),
        crate::acquisition::poll::PollWaker::default(),
    )
    .routes(&mut mux);
    let (status, body) = call_with(
        &mux.router(),
        Method::POST,
        "/api/v1/admin/release-searches",
        ADMIN,
        &json!({"kind": "text", "title": "Show", "profile_id": "pa"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["indexers_asked"], 1, "{body}");
}

#[tokio::test]
async fn a_title_grab_picks_only_a_client_its_tags_allow() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS).await;
    let (series, eps) = env.series(&shows, &[(1, 1), (1, 2)]).await;
    env.list(&[
        "Show.S01E01.720p.WEB-DL.H.264-GRP",
        "Show.S01E02.720p.WEB-DL.H.264-GRP",
    ]);
    env.second_client().await;
    env.tag_client("c1", &["kids"]).await;
    let search = |key: &str| format!("/api/v1/admin/episodes/{}/search", eps[key].id);

    // An untagged title passes over the first client (tagged) for the
    // untagged second one.
    let (status, body) = call(&env.app, Method::POST, &search("1.1"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "grabbed", "{body}");
    assert_eq!(body["grab"]["client_name"], "SAB 2");

    // No client matches: the grab fails and does not fall back.
    env.tag_client("c2", &["4k"]).await;
    let sent = env.grabs_sent();
    let (status, body) = call(&env.app, Method::POST, &search("1.2"), ADMIN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "no_download_client");
    assert_eq!(body["error"]["details"]["reason"], "tags");
    assert_eq!(env.grabs_sent(), sent);

    // The title takes the first client's tag: the grab goes there.
    env.tag_title(TITLE_SERIES, &series.id, "kids").await;
    let (status, body) = call(&env.app, Method::POST, &search("1.2"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["grab"]["client_name"], "SAB");
}

#[tokio::test]
async fn a_manual_grab_for_a_title_needs_a_client_its_tags_allow() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES).await;
    env.movie(&films).await;
    env.tag_client("c1", &["kids"]).await;
    let mut mux = api::Mux::new();
    crate::admin::acquisition::Handler::new(
        env.acq.clone(),
        env.quality.clone(),
        crate::acquisition::poll::PollWaker::default(),
    )
    .routes(&mut mux);
    let app = mux.router();
    let grab = |target: Option<Value>| {
        let mut body = json!({
            "indexer_id": "i1",
            "title": "The.Movie.2021.1080p.WEB-DL.H.264-GRP",
            "guid": "g-manual",
            "protocol": "usenet",
            "download_url": format!("{}/get/0", env.fake.url()),
        });
        if let Some(t) = target {
            body["target"] = t;
        }
        body.to_string()
    };
    let target = json!({"kind": "movie", "library_id": films.id, "title": "The Movie", "year": 2021, "tmdb_id": 603});
    // For the untagged film: the only client is tagged.
    let (status, body) = call_with(
        &app,
        Method::POST,
        "/api/v1/admin/grabs",
        ADMIN,
        &grab(Some(target.clone())),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "no_download_client");

    // The indexer pins the client: still refused for the untagged film.
    let mut s = env.acq.get_indexer("i1").await.unwrap().row.settings;
    s.download_client_id = Some("c1".into());
    env.acq
        .update_indexer("i1", &s, None, Some(true), Timestamp::now())
        .await
        .unwrap();
    let (status, body) = call_with(
        &app,
        Method::POST,
        "/api/v1/admin/grabs",
        ADMIN,
        &grab(Some(target)),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "no_download_client");
    assert_eq!(body["error"]["details"]["reason"], "indexer_client");

    // With no target the grab is for no title: tags do not apply.
    let (status, body) = call_with(
        &app,
        Method::POST,
        "/api/v1/admin/grabs",
        ADMIN,
        &grab(None),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["client_name"], "SAB");
}
