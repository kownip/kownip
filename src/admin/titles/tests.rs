use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::store::{title_folder, Store};
use super::*;
use crate::catalog::{
    Episode, Library, Movie, Season, Series, VideoFile, KIND_MOVIES, KIND_SHOWS, OWNER_EPISODE,
    OWNER_MOVIE,
};
use crate::platform::db::dbtest;
use crate::platform::identity::{with_user, User};

const ADMIN: Option<bool> = Some(true);

struct Env {
    app: axum::Router,
    catalog: Arc<crate::catalog::Store>,
    db: dbtest::TestDb,
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let mut mux = api::Mux::new();
    Handler::new(Store::new(db.db().clone())).routes(&mut mux);
    Env {
        app: mux.router(),
        catalog: Arc::new(crate::catalog::Store::new(db.db().clone())),
        db,
    }
}

async fn call(
    app: &axum::Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    admin: Option<bool>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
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
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

fn code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("")
}

fn field(body: &Value) -> &str {
    body["error"]["details"]["field"].as_str().unwrap_or("")
}

/// An ISO date `days` from today (negative: in the past).
fn day(days: i64) -> String {
    let now = Timestamp::now();
    let t = if days >= 0 {
        now.add(crate::timestamp::Duration(days * DAY.0))
    } else {
        now.sub(crate::timestamp::Duration(-days * DAY.0))
    };
    t.rfc3339()[..10].to_string()
}

async fn library(catalog: &crate::catalog::Store, kind: &str) -> Library {
    let mut library = Library {
        name: kind.to_string(),
        kind: kind.to_string(),
        root_path: format!("/media/{kind}"),
        ..Library::default()
    };
    catalog.create_library(&mut library).await.unwrap();
    library
}

async fn season(catalog: &crate::catalog::Store, series: &Series, number: i64) -> Season {
    let mut season = Season {
        series_id: series.id.clone(),
        number,
        ..Season::default()
    };
    catalog.create_season(&mut season).await.unwrap();
    season
}

async fn episode(
    catalog: &crate::catalog::Store,
    season: &Season,
    number: i64,
    air_date: &str,
) -> Episode {
    let mut episode = Episode {
        season_id: season.id.clone(),
        series_id: season.series_id.clone(),
        number,
        title: format!("E{number}"),
        air_date: air_date.to_string(),
        ..Episode::default()
    };
    catalog.save_episode(&mut episode).await.unwrap();
    episode
}

async fn file(
    catalog: &crate::catalog::Store,
    library: &Library,
    owner_kind: &str,
    owner_id: &str,
    rel: &str,
) {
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
    catalog.save_video_file(&mut file, &mut []).await.unwrap();
}

/// A series with specials, aired and unaired episodes, with and without
/// files:
///
/// - S00E01 aired long ago, no file
/// - S01E01 aired long ago, file; S01E02 aired long ago, no file
/// - S02E01 aired 10 days ago, file; S02E02 airs in 30 days, no file;
///   S02E03 has no air date, no file
struct Show {
    library: Library,
    series: Series,
    seasons: BTreeMap<i64, Season>,
    /// By `"s.e"`.
    episodes: BTreeMap<String, Episode>,
}

async fn show(catalog: &crate::catalog::Store) -> Show {
    let library = library(catalog, KIND_SHOWS).await;
    let mut series = Series {
        library_id: library.id.clone(),
        title: "Show".into(),
        sort_title: "Show".into(),
        ..Series::default()
    };
    catalog.create_series(&mut series).await.unwrap();
    let mut show = Show {
        library,
        series,
        seasons: BTreeMap::new(),
        episodes: BTreeMap::new(),
    };
    let plan: &[(i64, i64, String, bool)] = &[
        (0, 1, day(-400), false),
        (1, 1, day(-400), true),
        (1, 2, day(-393), false),
        (2, 1, day(-10), true),
        (2, 2, day(30), false),
        (2, 3, String::new(), false),
    ];
    for (s, e, air, has_file) in plan {
        if !show.seasons.contains_key(s) {
            let created = season(catalog, &show.series, *s).await;
            show.seasons.insert(*s, created);
        }
        let ep = episode(catalog, &show.seasons[s], *e, air).await;
        if *has_file {
            file(
                catalog,
                &show.library,
                OWNER_EPISODE,
                &ep.id,
                &format!("Show/Season {s}/Show S0{s}E0{e}.mkv"),
            )
            .await;
        }
        show.episodes.insert(format!("{s}.{e}"), ep);
    }
    show
}

/// The monitored episodes of a flags response, as `"s.e"`.
fn monitored_episodes(flags: &Value) -> Vec<String> {
    flags["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["monitored"] == true)
        .map(|e| format!("{}.{}", e["season"], e["number"]))
        .collect()
}

/// The season flags of a flags response, by number.
fn season_flags(flags: &Value) -> Vec<(i64, bool)> {
    flags["seasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["number"].as_i64().unwrap(), s["monitored"] == true))
        .collect()
}

async fn preset(env: &Env, series_id: &str, preset: &str) -> Value {
    let (status, body) = call(
        &env.app,
        Method::POST,
        &format!("/api/v1/admin/series/{series_id}/monitoring"),
        Some(json!({ "preset": preset })),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preset}: {body}");
    body
}

async fn create_profile(db: &dbtest::TestDb, id: &str) {
    let profile: crate::release::Profile = serde_json::from_value(json!({
        "name": "HD",
        "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
        "cutoff": 0,
        "upgrade_allowed": false,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    }))
    .unwrap();
    crate::admin::quality::store::Store::new(db.db().clone())
        .create_profile(id, &profile, Timestamp::now())
        .await
        .unwrap();
}

// --- access --------------------------------------------------------------

#[tokio::test]
async fn the_routes_need_an_administrator() {
    let env = env().await;
    let routes: &[(Method, &str, Option<Value>)] = &[
        (Method::GET, "/api/v1/admin/series/x/settings", None),
        (
            Method::PATCH,
            "/api/v1/admin/series/x/settings",
            Some(json!({})),
        ),
        (Method::GET, "/api/v1/admin/movies/x/settings", None),
        (
            Method::PATCH,
            "/api/v1/admin/movies/x/settings",
            Some(json!({})),
        ),
        (Method::GET, "/api/v1/admin/series/x/monitoring", None),
        (
            Method::POST,
            "/api/v1/admin/series/x/monitoring",
            Some(json!({"preset": "all"})),
        ),
        (
            Method::PATCH,
            "/api/v1/admin/seasons/x",
            Some(json!({"monitored": true})),
        ),
        (
            Method::PATCH,
            "/api/v1/admin/episodes/x",
            Some(json!({"monitored": true})),
        ),
        (
            Method::PUT,
            "/api/v1/admin/episodes/monitored",
            Some(json!({"ids": ["x"], "monitored": true})),
        ),
    ];
    for (method, uri, body) in routes {
        let (status, _) = call(&env.app, method.clone(), uri, body.clone(), Some(false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        let (status, _) = call(&env.app, method.clone(), uri, body.clone(), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        let (status, body) = call(&env.app, method.clone(), uri, body.clone(), ADMIN).await;
        // The bulk route names unknown ids as a bad request, not a 404.
        let (want_status, want_code) = if uri.ends_with("/monitored") {
            (StatusCode::BAD_REQUEST, "invalid_request")
        } else {
            (StatusCode::NOT_FOUND, "not_found")
        };
        assert_eq!(status, want_status, "{method} {uri}: {body}");
        assert_eq!(code(&body), want_code);
    }
}

// --- settings --------------------------------------------------------------

#[tokio::test]
async fn series_settings_read_and_change() {
    let env = env().await;
    let show = show(&env.catalog).await;
    create_profile(&env.db, "p1").await;
    env.db
        .query("INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES ('series', ?, 'kids', 1)")
        .bind(show.series.id.as_str())
        .execute(env.db.db())
        .await
        .unwrap();
    let uri = format!("/api/v1/admin/series/{}/settings", show.series.id);
    let (status, body) = call(&env.app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "id": show.series.id,
            "library_id": show.library.id,
            "monitored": false,
            "profile_id": null,
            "tags": ["kids"],
            "path": "Show",
            "series_type": "standard",
            "monitor_new_seasons": "all",
            "episode_order": "seasons",
        })
    );

    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({
            "monitored": true,
            "profile_id": "p1",
            "series_type": "anime",
            "monitor_new_seasons": "none",
            // Unchanged path, library and tags are accepted.
            "path": "/Show/",
            "library_id": show.library.id,
            "tags": ["Kids "],
        })),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["monitored"], true);
    assert_eq!(body["profile_id"], "p1");
    assert_eq!(body["series_type"], "anime");
    assert_eq!(body["monitor_new_seasons"], "none");
    let (_, again) = call(&env.app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(again, body);

    // null returns to the library default; absent fields stay.
    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"profile_id": null})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["profile_id"], Value::Null);
    assert_eq!(body["series_type"], "anime");
    assert_eq!(body["monitored"], true);
}

/// Records the series a settings change regrouped.
#[derive(Default)]
struct RegroupSpy(std::sync::Mutex<Vec<String>>);

impl Regroup for RegroupSpy {
    fn regroup<'a>(
        &'a self,
        series_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        self.0.lock().unwrap().push(series_id.to_string());
        Box::pin(async { Err("the provider is down".to_string()) })
    }
}

#[tokio::test]
async fn changing_the_episode_order_regroups_the_episodes() {
    let db = dbtest::open_test_db().await;
    let spy = Arc::new(RegroupSpy::default());
    let mut mux = api::Mux::new();
    Handler::new(Store::new(db.db().clone()))
        .with_regroup(Arc::clone(&spy) as Arc<dyn Regroup>)
        .routes(&mut mux);
    let env = Env {
        app: mux.router(),
        catalog: Arc::new(crate::catalog::Store::new(db.db().clone())),
        db,
    };
    let show = show(&env.catalog).await;
    let uri = format!("/api/v1/admin/series/{}/settings", show.series.id);
    let patch = |order: &str| Some(json!({ "episode_order": order }));

    let (status, body) = call(&env.app, Method::PATCH, &uri, patch("absolute"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["episode_order"], "absolute",
        "a failed regroup keeps the setting"
    );
    assert_eq!(*spy.0.lock().unwrap(), vec![show.series.id.clone()]);

    // The same order again moves nothing.
    let (status, _) = call(&env.app, Method::PATCH, &uri, patch("absolute"), ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(spy.0.lock().unwrap().len(), 1);
    // Other settings do not regroup.
    let (status, _) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"monitored": true})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(spy.0.lock().unwrap().len(), 1);

    let (status, body) = call(&env.app, Method::PATCH, &uri, patch("seasons"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["episode_order"], "seasons");
    assert_eq!(spy.0.lock().unwrap().len(), 2);

    let (status, body) = call(&env.app, Method::PATCH, &uri, patch("dvd"), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(spy.0.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn movie_settings_read_and_change() {
    let env = env().await;
    let library = library(&env.catalog, KIND_MOVIES).await;
    let mut movie = Movie {
        library_id: library.id.clone(),
        title: "Film".into(),
        sort_title: "Film".into(),
        year: 2020,
        ..Movie::default()
    };
    env.catalog.create_movie(&mut movie).await.unwrap();
    let uri = format!("/api/v1/admin/movies/{}/settings", movie.id);
    let (status, body) = call(&env.app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["path"], Value::Null, "no file, no path");
    assert_eq!(body["minimum_availability"], "released");
    assert!(body.get("series_type").is_none());
    assert!(body.get("episode_order").is_none());

    file(
        &env.catalog,
        &library,
        OWNER_MOVIE,
        &movie.id,
        "Film (2020)/Film (2020).mkv",
    )
    .await;
    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"monitored": true, "minimum_availability": "in_cinemas"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["monitored"], true);
    assert_eq!(body["minimum_availability"], "in_cinemas");
    assert_eq!(body["path"], "Film (2020)");
    assert_eq!(body["tags"], json!([]));

    // A series field on a film is an unknown field.
    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"series_type": "anime"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(field(&body), "series_type");
    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"episode_order": "absolute"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(field(&body), "episode_order");
}

#[tokio::test]
async fn settings_refusals() {
    let env = env().await;
    let show = show(&env.catalog).await;
    let uri = format!("/api/v1/admin/series/{}/settings", show.series.id);
    let cases: &[(Value, &str)] = &[
        (json!({"series_type": "weekly"}), "series_type"),
        (
            json!({"monitor_new_seasons": "some"}),
            "monitor_new_seasons",
        ),
        (
            json!({"minimum_availability": "released"}),
            "minimum_availability",
        ),
        (json!({"profile_id": "nope"}), "profile_id"),
        (json!({"profile_id": " "}), "profile_id"),
        (json!({"tags": ["a b"]}), "tags"),
        (json!({"tags": [""]}), "tags"),
        (json!({"tags": ["a".repeat(41)]}), "tags"),
        (json!({"tags": ["ok", "no_underscores"]}), "tags"),
        (json!({"monitored": "yes"}), "body"),
    ];
    for (patch, want) in cases {
        let (status, body) = call(&env.app, Method::PATCH, &uri, Some(patch.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{patch}: {body}");
        assert_eq!(field(&body), *want, "{patch}: {body}");
    }
    // A move needs the catalog and a scheduler (`moving_tests.rs`); without
    // them it is 501 and nothing changes.
    for patch in [
        json!({"path": "Elsewhere", "series_type": "anime"}),
        json!({"path": null}),
        json!({"library_id": "other"}),
    ] {
        let (status, body) = call(&env.app, Method::PATCH, &uri, Some(patch.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{patch}: {body}");
        assert_eq!(code(&body), "not_implemented");
    }
    // Nothing changed.
    let (_, body) = call(&env.app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(body["series_type"], "standard");
    assert_eq!(body["monitored"], false);
    assert_eq!(body["tags"], json!([]));

    let (status, _) = call(
        &env.app,
        Method::PATCH,
        "/api/v1/admin/movies/nope/settings",
        Some(json!({"monitored": true})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn settings_tags_replace_the_list() {
    let env = env().await;
    let show = show(&env.catalog).await;
    let uri = format!("/api/v1/admin/series/{}/settings", show.series.id);
    let tags_of = |body: &Value| body["tags"].clone();

    // Trimmed, lower-cased, repeats dropped, sorted.
    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"tags": [" Kids ", "kids", "Anime"]})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(tags_of(&body), json!(["anime", "kids"]));
    let (_, again) = call(&env.app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(tags_of(&again), json!(["anime", "kids"]));

    // The new list replaces the old one; a kept tag keeps its added_at.
    env.db
        .query("UPDATE title_tags SET added_at = 7 WHERE tag = 'kids'")
        .execute(env.db.db())
        .await
        .unwrap();
    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"tags": ["kids", "4k"]})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(tags_of(&body), json!(["4k", "kids"]));
    let row = env
        .db
        .query("SELECT added_at FROM title_tags WHERE tag = 'kids'")
        .fetch_one(env.db.db())
        .await
        .unwrap();
    assert_eq!(row.get::<i64>("added_at").unwrap(), 7);

    // Absent leaves them; an empty list clears them.
    let (_, body) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"monitored": true})),
        ADMIN,
    )
    .await;
    assert_eq!(tags_of(&body), json!(["4k", "kids"]));
    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"tags": []})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(tags_of(&body), json!([]));
    let (_, again) = call(&env.app, Method::GET, &uri, None, ADMIN).await;
    assert_eq!(tags_of(&again), json!([]));
}

#[tokio::test]
async fn the_tags_route_counts_every_use() {
    use crate::acquisition::clients::model::{ClientSettings, IndexerSettings};
    use crate::platform::secrets::Secret;
    let env = env().await;
    let show = show(&env.catalog).await;
    let library = library(&env.catalog, KIND_MOVIES).await;
    let mut movie = Movie {
        library_id: library.id.clone(),
        title: "Film".into(),
        sort_title: "Film".into(),
        year: 2020,
        ..Movie::default()
    };
    env.catalog.create_movie(&mut movie).await.unwrap();

    let (status, body) = call(&env.app, Method::GET, "/api/v1/admin/tags", None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"items": []}));

    for (uri, tags) in [
        (
            format!("/api/v1/admin/series/{}/settings", show.series.id),
            json!(["kids", "anime"]),
        ),
        (
            format!("/api/v1/admin/movies/{}/settings", movie.id),
            json!(["kids"]),
        ),
    ] {
        let (status, body) = call(
            &env.app,
            Method::PATCH,
            &uri,
            Some(json!({"tags": tags})),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let acq = crate::acquisition::clients::store::Store::new(env.db.db().clone());
    let indexer = IndexerSettings {
        name: "Feed".into(),
        kind: "newznab".into(),
        base_url: "http://127.0.0.1:1".into(),
        api_path: "/api".into(),
        categories: vec![2000],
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
        tags: vec!["anime".into(), "4k".into()],
        rss: true,
    };
    acq.create_indexer(
        "i1",
        &indexer,
        &Secret::new("k"),
        Some(true),
        Timestamp::now(),
    )
    .await
    .unwrap();
    let client = ClientSettings {
        name: "SAB".into(),
        kind: "sabnzbd".into(),
        host: "127.0.0.1".into(),
        port: 1,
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
        tags: vec!["4k".into()],
        fast_start: Default::default(),
    };
    acq.create_client("c1", &client, &Secret::new("k"), Timestamp::now())
        .await
        .unwrap();
    let mut other = client.clone();
    other.name = "SAB 2".into();
    acq.create_client("c2", &other, &Secret::new("k"), Timestamp::now())
        .await
        .unwrap();

    let (status, body) = call(&env.app, Method::GET, "/api/v1/admin/tags", None, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"items": [
            {"name": "4k", "titles": 0, "indexers": 1, "download_clients": 2},
            {"name": "anime", "titles": 1, "indexers": 1, "download_clients": 0},
            {"name": "kids", "titles": 2, "indexers": 0, "download_clients": 0},
        ]})
    );

    let (status, _) = call(
        &env.app,
        Method::GET,
        "/api/v1/admin/tags",
        None,
        Some(false),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&env.app, Method::GET, "/api/v1/admin/tags", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

// --- presets ---------------------------------------------------------------

/// A preset, the episodes it monitors (as `"s.e"`) and the season flags.
type PresetCase = (
    &'static str,
    &'static [&'static str],
    &'static [(i64, bool)],
);

#[tokio::test]
async fn each_preset_sets_its_episodes() {
    let env = env().await;
    let show = show(&env.catalog).await;
    let id = show.series.id.as_str();
    let cases: &[PresetCase] = &[
        (
            "all",
            &["1.1", "1.2", "2.1", "2.2", "2.3"],
            &[(0, false), (1, true), (2, true)],
        ),
        (
            "future",
            &["2.2", "2.3"],
            &[(0, false), (1, false), (2, true)],
        ),
        // Aired or not, as in Sonarr.
        (
            "missing",
            &["1.2", "2.2", "2.3"],
            &[(0, false), (1, true), (2, true)],
        ),
        (
            "existing",
            &["1.1", "2.1"],
            &[(0, false), (1, true), (2, true)],
        ),
        (
            "recent",
            &["2.1", "2.2", "2.3"],
            &[(0, false), (1, false), (2, true)],
        ),
        ("pilot", &["1.1"], &[(0, false), (1, true), (2, false)]),
        (
            "first_season",
            &["1.1", "1.2"],
            &[(0, false), (1, true), (2, false)],
        ),
        (
            "last_season",
            &["2.1", "2.2", "2.3"],
            &[(0, false), (1, false), (2, true)],
        ),
        ("none", &[], &[(0, false), (1, false), (2, false)]),
    ];
    // Specials keep their flags under every preset: run each one with
    // season 0 off, then on.
    for specials in [false, true] {
        let toggle = if specials {
            "monitor_specials"
        } else {
            "unmonitor_specials"
        };
        preset(&env, id, toggle).await;
        for (name, episodes, seasons) in cases {
            let flags = preset(&env, id, name).await;
            let mut want_episodes: Vec<&str> = episodes.to_vec();
            let mut want_seasons: Vec<(i64, bool)> = seasons.to_vec();
            if specials {
                want_episodes.insert(0, "0.1");
                want_seasons[0] = (0, true);
            }
            assert_eq!(
                monitored_episodes(&flags),
                want_episodes,
                "{name} {specials}"
            );
            assert_eq!(season_flags(&flags), want_seasons, "{name} {specials}");
            assert_eq!(flags["monitored"], true, "{name}: the series flag");
            assert_eq!(flags["id"], id);
        }
    }
}

#[tokio::test]
async fn none_leaves_the_series_flag_and_the_specials_presets_leave_the_rest() {
    let env = env().await;
    let show = show(&env.catalog).await;
    let id = show.series.id.as_str();
    let flags = preset(&env, id, "none").await;
    assert_eq!(
        flags["monitored"], false,
        "none does not turn the series on"
    );

    preset(&env, id, "first_season").await;
    let flags = preset(&env, id, "monitor_specials").await;
    assert_eq!(monitored_episodes(&flags), ["0.1", "1.1", "1.2"]);
    assert_eq!(season_flags(&flags), [(0, true), (1, true), (2, false)]);
    let flags = preset(&env, id, "unmonitor_specials").await;
    assert_eq!(monitored_episodes(&flags), ["1.1", "1.2"]);
    assert_eq!(season_flags(&flags), [(0, false), (1, true), (2, false)]);

    // A specials preset leaves a season the admin turned off alone.
    let s1 = &show.seasons[&1].id;
    call(
        &env.app,
        Method::PATCH,
        &format!("/api/v1/admin/seasons/{s1}"),
        Some(json!({"monitored": false})),
        ADMIN,
    )
    .await;
    let flags = preset(&env, id, "monitor_specials").await;
    assert_eq!(season_flags(&flags), [(0, true), (1, false), (2, false)]);

    let (_, read) = call(
        &env.app,
        Method::GET,
        &format!("/api/v1/admin/series/{id}/monitoring"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(read, flags);
}

#[tokio::test]
async fn a_bad_preset_is_refused() {
    let env = env().await;
    let show = show(&env.catalog).await;
    let uri = format!("/api/v1/admin/series/{}/monitoring", show.series.id);
    for body in [json!({"preset": "most"}), json!({})] {
        let (status, reply) = call(&env.app, Method::POST, &uri, Some(body.clone()), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {reply}");
        assert_eq!(code(&reply), "invalid_request");
        assert_eq!(field(&reply), "preset");
        assert_eq!(reply["error"]["details"]["allowed"][0], "all");
    }
    let (status, _) = call(
        &env.app,
        Method::POST,
        "/api/v1/admin/series/nope/monitoring",
        Some(json!({"preset": "all"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// --- flags -------------------------------------------------------------------

#[tokio::test]
async fn season_and_episode_toggles_keep_the_hierarchy() {
    let env = env().await;
    let show = show(&env.catalog).await;
    let id = show.series.id.as_str();
    preset(&env, id, "all").await;

    // Turning a season off leaves its episodes' flags.
    let s1 = &show.seasons[&1].id;
    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &format!("/api/v1/admin/seasons/{s1}"),
        Some(json!({"monitored": false})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"id": s1, "series_id": id, "number": 1, "monitored": false})
    );
    // One episode's toggle leaves its season.
    let e21 = &show.episodes["2.1"].id;
    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &format!("/api/v1/admin/episodes/{e21}"),
        Some(json!({"monitored": false})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["monitored"], false);
    assert_eq!(body["season"], 2);
    assert_eq!(body["number"], 1);
    assert_eq!(body["season_id"], show.seasons[&2].id);

    let (_, flags) = call(
        &env.app,
        Method::GET,
        &format!("/api/v1/admin/series/{id}/monitoring"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(
        monitored_episodes(&flags),
        ["1.1", "1.2", "2.2", "2.3"],
        "season 1's episodes keep their flags"
    );
    assert_eq!(season_flags(&flags), [(0, false), (1, false), (2, true)]);

    // Turning the season back on brings its episodes back.
    call(
        &env.app,
        Method::PATCH,
        &format!("/api/v1/admin/seasons/{s1}"),
        Some(json!({"monitored": true})),
        ADMIN,
    )
    .await;
    let (_, flags) = call(
        &env.app,
        Method::GET,
        &format!("/api/v1/admin/series/{id}/monitoring"),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(season_flags(&flags), [(0, false), (1, true), (2, true)]);

    let (status, body) = call(
        &env.app,
        Method::PATCH,
        &format!("/api/v1/admin/seasons/{s1}"),
        Some(json!({})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(field(&body), "monitored");
}

#[tokio::test]
async fn bulk_episode_flags() {
    let env = env().await;
    let show = show(&env.catalog).await;
    let ids: Vec<&str> = ["0.1", "2.2"]
        .iter()
        .map(|k| show.episodes[*k].id.as_str())
        .collect();
    let (status, body) = call(
        &env.app,
        Method::PUT,
        "/api/v1/admin/episodes/monitored",
        Some(json!({"ids": [ids[1], ids[0], ids[0]], "monitored": true})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|e| e["monitored"] == true));
    let (_, flags) = call(
        &env.app,
        Method::GET,
        &format!("/api/v1/admin/series/{}/monitoring", show.series.id),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(monitored_episodes(&flags), ["0.1", "2.2"]);
    assert_eq!(
        season_flags(&flags),
        [(0, false), (1, false), (2, false)],
        "episode flags leave the seasons alone"
    );

    // Unknown ids are named and nothing changes.
    let (status, body) = call(
        &env.app,
        Method::PUT,
        "/api/v1/admin/episodes/monitored",
        Some(json!({"ids": [ids[0], "ghost"], "monitored": false})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "invalid_request");
    assert_eq!(body["error"]["details"]["unknown_ids"], json!(["ghost"]));
    let (_, flags) = call(
        &env.app,
        Method::GET,
        &format!("/api/v1/admin/series/{}/monitoring", show.series.id),
        None,
        ADMIN,
    )
    .await;
    assert_eq!(monitored_episodes(&flags), ["0.1", "2.2"]);

    let too_many: Vec<String> = (0..=MAX_BULK_EPISODES).map(|i| format!("e{i}")).collect();
    for body in [
        json!({"ids": too_many, "monitored": true}),
        json!({"ids": [], "monitored": true}),
        json!({"ids": [ids[0]]}),
    ] {
        let (status, reply) = call(
            &env.app,
            Method::PUT,
            "/api/v1/admin/episodes/monitored",
            Some(body),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{reply}");
        assert_eq!(code(&reply), "invalid_request");
    }
}

// --- new seasons -----------------------------------------------------------

#[tokio::test]
async fn new_seasons_follow_monitor_new_seasons() {
    let env = env().await;
    let show = show(&env.catalog).await;
    let flags = Store::new(env.db.db().clone());
    // An unmonitored series: a new season stays off.
    let s3 = season(&env.catalog, &show.series, 3).await;
    let e31 = episode(&env.catalog, &s3, 1, "").await;
    let got = flags.flags(&show.series.id).await.unwrap();
    let flag_of = |f: &super::store::SeriesFlags, id: &str| {
        f.seasons
            .iter()
            .map(|s| (s.id.clone(), s.monitored))
            .chain(f.episodes.iter().map(|e| (e.id.clone(), e.monitored)))
            .find(|(i, _)| i == id)
            .unwrap()
            .1
    };
    assert!(!flag_of(&got, &s3.id));
    assert!(!flag_of(&got, &e31.id));

    // Monitored with `all`: a new season and its episodes are on.
    let uri = format!("/api/v1/admin/series/{}/settings", show.series.id);
    call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"monitored": true})),
        ADMIN,
    )
    .await;
    let s4 = season(&env.catalog, &show.series, 4).await;
    let e41 = episode(&env.catalog, &s4, 1, "").await;
    // A new episode in an existing season inherits its flag.
    let e32 = episode(&env.catalog, &s3, 2, "").await;
    let got = flags.flags(&show.series.id).await.unwrap();
    assert!(flag_of(&got, &s4.id));
    assert!(flag_of(&got, &e41.id));
    assert!(!flag_of(&got, &e32.id), "season 3 is off");
    let e42 = episode(&env.catalog, &s4, 2, "").await;
    let got = flags.flags(&show.series.id).await.unwrap();
    assert!(flag_of(&got, &e42.id), "season 4 is on");

    // `none`: a new season stays off.
    call(
        &env.app,
        Method::PATCH,
        &uri,
        Some(json!({"monitor_new_seasons": "none"})),
        ADMIN,
    )
    .await;
    let s5 = season(&env.catalog, &show.series, 5).await;
    let e51 = episode(&env.catalog, &s5, 1, "").await;
    let got = flags.flags(&show.series.id).await.unwrap();
    assert!(!flag_of(&got, &s5.id));
    assert!(!flag_of(&got, &e51.id));
}

#[tokio::test]
async fn new_specials_and_old_seasons_are_not_monitored() {
    let env = env().await;
    let library = library(&env.catalog, KIND_SHOWS).await;
    let mut series = Series {
        library_id: library.id.clone(),
        title: "Fresh".into(),
        sort_title: "Fresh".into(),
        ..Series::default()
    };
    env.catalog.create_series(&mut series).await.unwrap();
    call(
        &env.app,
        Method::PATCH,
        &format!("/api/v1/admin/series/{}/settings", series.id),
        Some(json!({"monitored": true})),
        ADMIN,
    )
    .await;
    let mut created = Vec::new();
    for (number, air_date) in [
        (0, String::new()),
        (1, day(-400)),
        (2, day(0)),
        (3, day(60)),
        (4, String::new()),
    ] {
        let mut s = Season {
            series_id: series.id.clone(),
            number,
            air_date,
            ..Season::default()
        };
        env.catalog.create_season(&mut s).await.unwrap();
        created.push(s);
    }
    let flags = Store::new(env.db.db().clone())
        .flags(&series.id)
        .await
        .unwrap();
    let got: Vec<(i64, bool)> = flags
        .seasons
        .iter()
        .map(|s| (s.number, s.monitored))
        .collect();
    // Specials never; a season that aired before the series was added is
    // not new; one airing from that day on, or with no date yet, is.
    assert_eq!(
        got,
        [(0, false), (1, false), (2, true), (3, true), (4, true)]
    );
}

/// A request made before its title is in the library: the scan adds the
/// rows unlinked, the metadata refresh links them and adds the guide rows.
#[tokio::test]
async fn a_request_monitors_its_title_once_the_title_arrives() {
    use crate::acquisition::requests::{state, Actor, NewRequest, Requests};
    let env = env().await;
    create_profile(&env.db, "p1").await;
    let shows = library(&env.catalog, KIND_SHOWS).await;
    let films = library(&env.catalog, KIND_MOVIES).await;
    let mut series_meta = crate::catalog::TitleMetadata {
        kind: "series".into(),
        provider: "tmdb".into(),
        provider_id: "10".into(),
        title: "Later".into(),
        ..crate::catalog::TitleMetadata::default()
    };
    env.catalog
        .upsert_title_metadata(&mut series_meta)
        .await
        .unwrap();
    let mut movie_meta = crate::catalog::TitleMetadata {
        kind: "movie".into(),
        provider: "tmdb".into(),
        provider_id: "11".into(),
        title: "Later Film".into(),
        ..crate::catalog::TitleMetadata::default()
    };
    env.catalog
        .upsert_title_metadata(&mut movie_meta)
        .await
        .unwrap();
    let requests = Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        crate::platform::background::Background::new(),
        crate::acquisition::poll::PollWaker::default(),
    );
    let admin = Actor {
        id: "u1".into(),
        is_admin: true,
    };
    let asked = requests
        .create(
            &admin,
            NewRequest {
                metadata_id: series_meta.id.clone(),
                library_id: shows.id.clone(),
                profile_id: None,
                season: Some(2),
                episodes: vec![1, 3],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(asked.state, state::WANTED);
    let film = requests
        .create(
            &admin,
            NewRequest {
                metadata_id: movie_meta.id.clone(),
                library_id: films.id.clone(),
                profile_id: None,
                season: None,
                episodes: Vec::new(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    // The import made the film request available; its scan comes after.
    env.db
        .query("UPDATE requests SET state = ? WHERE id = ?")
        .bind(state::AVAILABLE)
        .bind(film.id.as_str())
        .execute(env.db.db())
        .await
        .unwrap();

    // The scan: the imported episodes, not linked yet.
    let mut series = Series {
        library_id: shows.id.clone(),
        title: "Later".into(),
        sort_title: "Later".into(),
        ..Series::default()
    };
    env.catalog.create_series(&mut series).await.unwrap();
    let s2 = season(&env.catalog, &series, 2).await;
    episode(&env.catalog, &s2, 1, &day(-30)).await;
    episode(&env.catalog, &s2, 3, &day(-16)).await;
    let titles = Store::new(env.db.db().clone());
    assert!(!titles.flags(&series.id).await.unwrap().monitored);

    // The refresh links the series, then adds the guide rows. The request
    // already added the title to the library, so the scanned row joins
    // that one: a library holds one row per title.
    let series_id = env
        .catalog
        .link_metadata(
            crate::catalog::OWNER_SERIES,
            &series.id,
            &series_meta.id,
            &[],
        )
        .await
        .unwrap();
    assert_ne!(series_id, series.id, "the request's row is older");
    // Season 2 moved over with the merge.
    let s2 = Season {
        series_id: series_id.clone(),
        ..s2
    };
    let mut s1 = Season {
        series_id: series_id.clone(),
        number: 1,
        air_date: day(-400),
        ..Season::default()
    };
    env.catalog.create_season(&mut s1).await.unwrap();
    episode(&env.catalog, &s1, 1, &day(-400)).await;
    episode(&env.catalog, &s2, 2, &day(-23)).await;
    episode(&env.catalog, &s2, 4, &day(-9)).await;
    let flags = titles.flags(&series_id).await.unwrap();
    assert!(flags.monitored);
    let on: Vec<String> = flags
        .episodes
        .iter()
        .filter(|e| e.monitored)
        .map(|e| format!("{}.{}", e.season, e.number))
        .collect();
    assert_eq!(
        on,
        ["2.1", "2.3"],
        "unlisted episodes that aired before the series was added stay off"
    );
    let seasons: Vec<(i64, bool)> = flags
        .seasons
        .iter()
        .map(|s| (s.number, s.monitored))
        .collect();
    assert_eq!(seasons, [(1, false), (2, true)]);

    // The administrator turns season 2 on; new airings follow the season
    // although the request is still open.
    let (status, _) = call(
        &env.app,
        Method::PATCH,
        &format!("/api/v1/admin/seasons/{}", s2.id),
        Some(json!({"monitored": true})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let e25 = episode(&env.catalog, &s2, 5, &day(30)).await;
    let e26 = episode(&env.catalog, &s2, 6, "").await;
    let flags = titles.flags(&series_id).await.unwrap();
    for id in [&e25.id, &e26.id] {
        let e = flags.episodes.iter().find(|e| &e.id == id).unwrap();
        assert!(e.monitored, "S2E{} follows its season", e.number);
    }
    let off: Vec<String> = flags
        .episodes
        .iter()
        .filter(|e| !e.monitored)
        .map(|e| format!("{}.{}", e.season, e.number))
        .collect();
    assert_eq!(off, ["1.1", "2.2", "2.4"]);

    // The film: scanned, then linked. The request's own row is gone first
    // (an admin removed it), so the link itself must monitor the new row
    // rather than inherit the flag through a merge (one row per title).
    let held: Vec<String> = env
        .db
        .query("SELECT id FROM movies WHERE metadata_id = ?")
        .bind(movie_meta.id.as_str())
        .fetch_all(env.db.db())
        .await
        .unwrap()
        .iter()
        .map(|row| row.get("id").unwrap())
        .collect();
    assert_eq!(held.len(), 1, "the request added the film");
    for id in held {
        env.catalog.delete_movie(&id, &[]).await.unwrap();
    }
    let mut movie = Movie {
        library_id: films.id.clone(),
        title: "Later Film".into(),
        sort_title: "Later Film".into(),
        ..Movie::default()
    };
    env.catalog.create_movie(&mut movie).await.unwrap();
    let settings = titles
        .settings(super::store::Kind::Movie, &movie.id)
        .await
        .unwrap();
    assert!(!settings.monitored);
    env.catalog
        .link_metadata(crate::catalog::OWNER_MOVIE, &movie.id, &movie_meta.id, &[])
        .await
        .unwrap();
    let settings = titles
        .settings(super::store::Kind::Movie, &movie.id)
        .await
        .unwrap();
    assert!(settings.monitored);
}

#[tokio::test]
async fn closed_or_pending_requests_monitor_nothing() {
    use crate::acquisition::requests::{state, Actor, NewRequest, Requests};
    let env = env().await;
    create_profile(&env.db, "p1").await;
    let films = library(&env.catalog, KIND_MOVIES).await;
    let mut meta = crate::catalog::TitleMetadata {
        kind: "movie".into(),
        provider: "tmdb".into(),
        provider_id: "12".into(),
        title: "Declined".into(),
        ..crate::catalog::TitleMetadata::default()
    };
    env.catalog.upsert_title_metadata(&mut meta).await.unwrap();
    let requests = Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        crate::platform::background::Background::new(),
        crate::acquisition::poll::PollWaker::default(),
    );
    let r = requests
        .create(
            &Actor {
                id: "u1".into(),
                is_admin: true,
            },
            NewRequest {
                metadata_id: meta.id.clone(),
                library_id: films.id.clone(),
                profile_id: None,
                season: None,
                episodes: Vec::new(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let titles = Store::new(env.db.db().clone());
    for closed in [state::PENDING, state::DECLINED, state::CANCELLED] {
        env.db
            .query("UPDATE requests SET state = ? WHERE id = ?")
            .bind(closed)
            .bind(r.id.as_str())
            .execute(env.db.db())
            .await
            .unwrap();
        // Each pass starts with no row for the title: the request's own
        // row, or the last pass's, would take the scanned row in (one row
        // per title) and bring its monitored flag along.
        let held: Vec<String> = env
            .db
            .query("SELECT id FROM movies WHERE metadata_id = ?")
            .bind(meta.id.as_str())
            .fetch_all(env.db.db())
            .await
            .unwrap()
            .iter()
            .map(|row| row.get("id").unwrap())
            .collect();
        for id in held {
            env.catalog.delete_movie(&id, &[]).await.unwrap();
        }
        let mut movie = Movie {
            library_id: films.id.clone(),
            title: "Declined".into(),
            sort_title: "Declined".into(),
            ..Movie::default()
        };
        env.catalog.create_movie(&mut movie).await.unwrap();
        env.catalog
            .link_metadata(crate::catalog::OWNER_MOVIE, &movie.id, &meta.id, &[])
            .await
            .unwrap();
        let settings = titles
            .settings(super::store::Kind::Movie, &movie.id)
            .await
            .unwrap();
        assert!(!settings.monitored, "{closed}");
    }
}

#[test]
fn open_request_states_are_the_request_states() {
    use crate::acquisition::requests::state;
    assert_eq!(
        crate::catalog::monitoring::OPEN_REQUEST_STATES,
        [state::WANTED, state::GRABBED, state::AVAILABLE]
    );
}

// --- requests --------------------------------------------------------------

async fn link_metadata(env: &Env, table: &str, id: &str, kind: &str, provider_id: &str) -> String {
    let mut title = crate::catalog::TitleMetadata {
        kind: kind.to_string(),
        provider: "tmdb".into(),
        provider_id: provider_id.into(),
        title: "Asked".into(),
        ..crate::catalog::TitleMetadata::default()
    };
    env.catalog.upsert_title_metadata(&mut title).await.unwrap();
    env.db
        .query(&format!("UPDATE {table} SET metadata_id = ? WHERE id = ?"))
        .bind(title.id.as_str())
        .bind(id)
        .execute(env.db.db())
        .await
        .unwrap();
    title.id
}

#[tokio::test]
async fn an_approved_request_monitors_what_it_asks_for() {
    use crate::acquisition::requests::{state, Actor, NewRequest, Requests};
    let env = env().await;
    create_profile(&env.db, "p1").await;
    let show = show(&env.catalog).await;
    let series_meta = link_metadata(&env, "series", &show.series.id, "series", "1").await;
    let films = library(&env.catalog, KIND_MOVIES).await;
    let mut movie = Movie {
        library_id: films.id.clone(),
        title: "Film".into(),
        sort_title: "Film".into(),
        ..Movie::default()
    };
    env.catalog.create_movie(&mut movie).await.unwrap();
    let movie_meta = link_metadata(&env, "movies", &movie.id, "movie", "2").await;
    let requests = Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        crate::platform::background::Background::new(),
        crate::acquisition::poll::PollWaker::default(),
    );
    let user = Actor {
        id: "u2".into(),
        is_admin: false,
    };
    let admin = Actor {
        id: "u1".into(),
        is_admin: true,
    };

    // A user's request waits; nothing is monitored until it is approved.
    let pending = requests
        .create(
            &user,
            NewRequest {
                metadata_id: series_meta.clone(),
                library_id: show.library.id.clone(),
                profile_id: None,
                season: Some(2),
                episodes: vec![1, 3],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(pending.state, state::PENDING);
    let titles = Store::new(env.db.db().clone());
    let flags = titles.flags(&show.series.id).await.unwrap();
    assert!(!flags.monitored);
    assert!(flags.episodes.iter().all(|e| !e.monitored));

    requests.approve(&admin, &pending.id).await.unwrap();
    let flags = titles.flags(&show.series.id).await.unwrap();
    assert!(flags.monitored);
    let on: Vec<String> = flags
        .episodes
        .iter()
        .filter(|e| e.monitored)
        .map(|e| format!("{}.{}", e.season, e.number))
        .collect();
    assert_eq!(on, ["2.1", "2.3"]);
    let seasons: Vec<(i64, bool)> = flags
        .seasons
        .iter()
        .map(|s| (s.number, s.monitored))
        .collect();
    assert_eq!(seasons, [(0, false), (1, false), (2, true)]);

    // An administrator's whole-season request starts wanted.
    requests
        .create(
            &admin,
            NewRequest {
                metadata_id: series_meta,
                library_id: show.library.id.clone(),
                profile_id: None,
                season: Some(1),
                episodes: Vec::new(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let flags = titles.flags(&show.series.id).await.unwrap();
    let on: Vec<String> = flags
        .episodes
        .iter()
        .filter(|e| e.monitored)
        .map(|e| format!("{}.{}", e.season, e.number))
        .collect();
    assert_eq!(on, ["1.1", "1.2", "2.1", "2.3"]);

    // A film.
    requests
        .create(
            &admin,
            NewRequest {
                metadata_id: movie_meta,
                library_id: films.id.clone(),
                profile_id: None,
                season: None,
                episodes: Vec::new(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let settings = titles
        .settings(super::store::Kind::Movie, &movie.id)
        .await
        .unwrap();
    assert!(settings.monitored);

    // A title in no library yet: the request goes on, nothing to flag.
    let mut absent = crate::catalog::TitleMetadata {
        kind: "movie".into(),
        provider: "tmdb".into(),
        provider_id: "3".into(),
        title: "Elsewhere".into(),
        ..crate::catalog::TitleMetadata::default()
    };
    env.catalog
        .upsert_title_metadata(&mut absent)
        .await
        .unwrap();
    let r = requests
        .create(
            &admin,
            NewRequest {
                metadata_id: absent.id,
                library_id: films.id.clone(),
                profile_id: None,
                season: None,
                episodes: Vec::new(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(r.state, state::WANTED);
}

// --- request options (T8) ---------------------------------------------------

/// A show (see [`show`]) linked to a guide row, and requests over the
/// catalog.
async fn requested_show(env: &Env) -> (Show, String, crate::acquisition::requests::Requests) {
    create_profile(&env.db, "p1").await;
    let show = show(&env.catalog).await;
    let meta = link_metadata(env, "series", &show.series.id, "series", "1").await;
    let requests = crate::acquisition::requests::Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        crate::platform::background::Background::new(),
        crate::acquisition::poll::PollWaker::default(),
    );
    (show, meta, requests)
}

const T8_ADMIN: crate::acquisition::requests::Actor = crate::acquisition::requests::Actor {
    id: String::new(),
    is_admin: true,
};

fn series_request(
    meta: &str,
    library: &str,
    seasons: &[u32],
    options: crate::acquisition::requests::TitleOptions,
) -> crate::acquisition::requests::NewRequest {
    crate::acquisition::requests::NewRequest {
        metadata_id: meta.to_string(),
        library_id: library.to_string(),
        seasons: seasons.to_vec(),
        options,
        ..Default::default()
    }
}

fn on_episodes(flags: &super::store::SeriesFlags) -> Vec<String> {
    flags
        .episodes
        .iter()
        .filter(|e| e.monitored)
        .map(|e| format!("{}.{}", e.season, e.number))
        .collect()
}

#[tokio::test]
async fn a_series_requests_options_are_written_to_the_title() {
    use crate::acquisition::requests::{state, TitleOptions};
    let env = env().await;
    let (show, meta, requests) = requested_show(&env).await;
    let made = requests
        .create_all(
            &T8_ADMIN,
            series_request(
                &meta,
                &show.library.id,
                &[1, 2],
                TitleOptions {
                    tags: vec!["anime-x".into()],
                    series_type: Some("anime".into()),
                    monitor_new_seasons: Some("none".into()),
                    monitor: Some("missing".into()),
                    search: false,
                    ..Default::default()
                },
            ),
        )
        .await
        .unwrap();
    assert_eq!(made.len(), 2);
    assert!(made
        .iter()
        .all(|r| r.state == state::WANTED && r.searched_at.is_none()));
    let titles = Store::new(env.db.db().clone());
    let settings = titles
        .settings(super::store::Kind::Series, &show.series.id)
        .await
        .unwrap();
    assert!(settings.monitored);
    assert_eq!(settings.series_type.as_deref(), Some("anime"));
    assert_eq!(settings.monitor_new_seasons.as_deref(), Some("none"));
    assert_eq!(settings.tags, ["anime-x"]);
    let flags = titles.flags(&show.series.id).await.unwrap();
    assert_eq!(
        on_episodes(&flags),
        ["1.2", "2.2", "2.3"],
        "the episodes without a file"
    );
    // The settings are written once: a later change by an administrator
    // stays.
    let stored = requests
        .store()
        .list(&Default::default())
        .await
        .unwrap()
        .items;
    assert!(stored.iter().any(|r| r.options.applied), "{stored:?}");
    let (status, _) = call(
        &env.app,
        Method::PATCH,
        &format!("/api/v1/admin/series/{}/settings", show.series.id),
        Some(json!({"series_type": "daily"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    episode(&env.catalog, &show.seasons[&2], 4, &day(40)).await;
    let settings = titles
        .settings(super::store::Kind::Series, &show.series.id)
        .await
        .unwrap();
    assert_eq!(settings.series_type.as_deref(), Some("daily"));
}

#[tokio::test]
async fn each_monitor_value_picks_its_episodes_inside_the_asked_seasons() {
    use crate::acquisition::requests::TitleOptions;
    // The show: 0.1; 1.1 (file), 1.2; 2.1 (file, aired), 2.2 (airs later),
    // 2.3 (undated).
    let cases: &[(&str, &[u32], &[&str])] = &[
        ("all", &[1, 2], &["1.1", "1.2", "2.1", "2.2", "2.3"]),
        ("future", &[1, 2], &["2.2", "2.3"]),
        ("missing", &[1, 2], &["1.2", "2.2", "2.3"]),
        ("existing", &[1, 2], &["1.1", "2.1"]),
        ("first", &[1, 2], &["1.1", "1.2"]),
        ("latest", &[1, 2], &["2.1", "2.2", "2.3"]),
        ("none", &[1, 2], &[]),
        // The seasons limit what is requested; the rule picks inside them.
        ("all", &[2], &["2.1", "2.2", "2.3"]),
        ("latest", &[1], &[]),
        ("first", &[2], &[]),
        ("existing", &[2], &["2.1"]),
    ];
    for (monitor, seasons, want) in cases {
        let env = env().await;
        let (show, meta, requests) = requested_show(&env).await;
        requests
            .create_all(
                &T8_ADMIN,
                series_request(
                    &meta,
                    &show.library.id,
                    seasons,
                    TitleOptions {
                        monitor: Some(monitor.to_string()),
                        search: false,
                        ..Default::default()
                    },
                ),
            )
            .await
            .unwrap();
        let flags = Store::new(env.db.db().clone())
            .flags(&show.series.id)
            .await
            .unwrap();
        assert_eq!(on_episodes(&flags), *want, "{monitor} {seasons:?}");
        assert_eq!(
            flags.monitored,
            !want.is_empty(),
            "{monitor} {seasons:?}: the series is monitored when the rule takes a season"
        );
    }
}

#[tokio::test]
async fn new_episodes_follow_the_requests_monitor_rule() {
    use crate::acquisition::requests::TitleOptions;
    let env = env().await;
    let (show, meta, requests) = requested_show(&env).await;
    requests
        .create_all(
            &T8_ADMIN,
            series_request(
                &meta,
                &show.library.id,
                &[2],
                TitleOptions {
                    monitor: Some("future".into()),
                    search: false,
                    ..Default::default()
                },
            ),
        )
        .await
        .unwrap();
    let later = episode(&env.catalog, &show.seasons[&2], 4, &day(60)).await;
    let aired = episode(&env.catalog, &show.seasons[&2], 5, &day(-5)).await;
    let flags = Store::new(env.db.db().clone())
        .flags(&show.series.id)
        .await
        .unwrap();
    let flag = |id: &str| {
        flags
            .episodes
            .iter()
            .find(|e| e.id == id)
            .unwrap()
            .monitored
    };
    assert!(flag(&later.id), "a later airing is future");
    assert!(!flag(&aired.id), "an aired one is not");
}

#[tokio::test]
async fn a_series_request_with_no_seasons_takes_every_guide_season_but_the_specials() {
    let env = env().await;
    let (show, meta, requests) = requested_show(&env).await;
    let season = |number: i64, episodes: i64| crate::catalog::GuideSeason {
        number,
        episode_count: episodes,
        episodes: (1..=episodes)
            .map(|n| crate::catalog::GuideEpisode {
                number: n,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    env.catalog
        .replace_title_guide(
            &meta,
            "tmdb",
            "1",
            &[season(0, 1), season(1, 2), season(2, 3)],
        )
        .await
        .unwrap();
    let made = requests
        .create_all(
            &T8_ADMIN,
            crate::acquisition::requests::NewRequest {
                metadata_id: meta.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let got: Vec<(Option<u32>, &str)> = made
        .iter()
        .map(|r| (r.season, r.library_id.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (Some(1), show.library.id.as_str()),
            (Some(2), show.library.id.as_str())
        ]
    );
    let options = requests.options(&T8_ADMIN, true, &meta).await.unwrap();
    let seasons: Vec<(u32, u32)> = options
        .seasons
        .iter()
        .map(|s| (s.number, s.episode_count))
        .collect();
    assert_eq!(seasons, [(0, 1), (1, 2), (2, 3)]);
}

#[tokio::test]
async fn a_film_requests_options_are_written_to_the_title() {
    use crate::acquisition::requests::{NewRequest, Requests, TitleOptions};
    let env = env().await;
    create_profile(&env.db, "p1").await;
    let films = library(&env.catalog, KIND_MOVIES).await;
    let mut movie = Movie {
        library_id: films.id.clone(),
        title: "Film".into(),
        sort_title: "Film".into(),
        ..Movie::default()
    };
    env.catalog.create_movie(&mut movie).await.unwrap();
    let meta = link_metadata(&env, "movies", &movie.id, "movie", "2").await;
    let requests = Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        crate::platform::background::Background::new(),
        crate::acquisition::poll::PollWaker::default(),
    );
    requests
        .create(
            &T8_ADMIN,
            NewRequest {
                metadata_id: meta,
                options: TitleOptions {
                    tags: vec!["kids".into()],
                    minimum_availability: Some("announced".into()),
                    search: false,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let settings = Store::new(env.db.db().clone())
        .settings(super::store::Kind::Movie, &movie.id)
        .await
        .unwrap();
    assert!(settings.monitored);
    assert_eq!(settings.minimum_availability.as_deref(), Some("announced"));
    assert_eq!(settings.tags, ["kids"]);
}

// --- delete ------------------------------------------------------------------

#[tokio::test]
async fn deleting_a_title_deletes_its_history() {
    let env = env().await;
    let library = library(&env.catalog, KIND_SHOWS).await;
    let mut series = Series {
        library_id: library.id.clone(),
        title: "Gone".into(),
        sort_title: "Gone".into(),
        ..Series::default()
    };
    env.catalog.create_series(&mut series).await.unwrap();
    for (id, title_id) in [("h1", series.id.as_str()), ("h2", "other")] {
        env.db
            .query(
                "INSERT INTO title_history (id, title_kind, title_id, event, created_at) \
                 VALUES (?, 'series', ?, 'grabbed', 1)",
            )
            .bind(id)
            .bind(title_id)
            .execute(env.db.db())
            .await
            .unwrap();
    }
    env.catalog.delete_series(&series.id, &[]).await.unwrap();
    let rows = env
        .db
        .query("SELECT id FROM title_history ORDER BY id")
        .fetch_all(env.db.db())
        .await
        .unwrap();
    let left: Vec<String> = rows.iter().map(|r| r.get("id").unwrap()).collect();
    assert_eq!(left, ["h2"]);
}

// --- the title folder ------------------------------------------------------

#[test]
fn the_title_folder_is_the_common_parent() {
    let paths = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(title_folder(&[], false), None);
    assert_eq!(
        title_folder(&paths(&["Film (2020)/Film (2020).mkv"]), false).as_deref(),
        Some("Film (2020)")
    );
    assert_eq!(
        title_folder(&paths(&["loose.mkv"]), false).as_deref(),
        Some("")
    );
    assert_eq!(
        title_folder(
            &paths(&["Show/Season 1/a.mkv", "Show/Season 2/b.mkv"]),
            true
        )
        .as_deref(),
        Some("Show")
    );
    for one in [
        "Show/Season 01/a.mkv",
        "Show/Specials/a.mkv",
        "Show/S2/a.mkv",
    ] {
        assert_eq!(
            title_folder(&paths(&[one]), true).as_deref(),
            Some("Show"),
            "{one}"
        );
    }
    assert_eq!(
        title_folder(&paths(&["Show/Season 1/a.mkv"]), false).as_deref(),
        Some("Show/Season 1"),
        "a film keeps every folder"
    );
    assert_eq!(
        title_folder(&paths(&["Shows/Sopranos/a.mkv"]), true).as_deref(),
        Some("Shows/Sopranos")
    );
}
