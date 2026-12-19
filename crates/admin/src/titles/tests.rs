use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::store::Store;
use super::*;
use moss_catalog::{
    Episode, Library, Movie, Season, Series, VideoFile, KIND_MOVIES, KIND_SHOWS, OWNER_EPISODE,
};
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};

const ADMIN: Option<bool> = Some(true);

struct Env {
    app: axum::Router,
    catalog: Arc<moss_catalog::Store>,
    db: dbtest::TestDb,
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let mut mux = api::Mux::new();
    Handler::new(Store::new(db.db().clone())).routes(&mut mux);
    Env {
        app: mux.router(),
        catalog: Arc::new(moss_catalog::Store::new(db.db().clone())),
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

/// An ISO date `days` from today (negative: in the past).
fn day(days: i64) -> String {
    let now = Timestamp::now();
    let t = if days >= 0 {
        now.add(moss_platform::timestamp::Duration(days * DAY.0))
    } else {
        now.sub(moss_platform::timestamp::Duration(-days * DAY.0))
    };
    t.rfc3339()[..10].to_string()
}

async fn library(catalog: &moss_catalog::Store, kind: &str) -> Library {
    let mut library = Library {
        name: kind.to_string(),
        kind: kind.to_string(),
        root_path: format!("/media/{kind}"),
        ..Library::default()
    };
    catalog.create_library(&mut library).await.unwrap();
    library
}

async fn season(catalog: &moss_catalog::Store, series: &Series, number: i64) -> Season {
    let mut season = Season {
        series_id: series.id.clone(),
        number,
        ..Season::default()
    };
    catalog.create_season(&mut season).await.unwrap();
    season
}

async fn episode(
    catalog: &moss_catalog::Store,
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
    catalog: &moss_catalog::Store,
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

async fn show(catalog: &moss_catalog::Store) -> Show {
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
    let profile: moss_release::Profile = serde_json::from_value(json!({
        "name": "HD",
        "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
        "cutoff": 0,
        "upgrade_allowed": false,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    }))
    .unwrap();
    moss_acquisition::quality::Store::new(db.db().clone())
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
async fn the_tags_route_counts_every_use() {
    use moss_acquisition::clients::model::{ClientSettings, IndexerSettings};
    use moss_platform::secrets::Secret;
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
    let acq = moss_acquisition::clients::store::Store::new(env.db.db().clone());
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
        multi_languages: Vec::new(),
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
        mode: None,
        accounts: Vec::new(),
        speed_limit_bytes_per_second: None,
        active_jobs: None,
        verify: None,
        repair: None,
        on_unhealthy: None,
        paused: false,
        resume_at: None,
        seed_ratio: None,
        seed_minutes: None,
        on_import_failure: None,
        redownload_failed: None,
        tags: vec!["4k".into()],
        path_mappings: Vec::new(),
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

// --- flags -------------------------------------------------------------------

// --- new seasons -----------------------------------------------------------

/// A request made before its title is in the library: the scan adds the
/// rows unlinked, the metadata refresh links them and adds the guide rows.
#[tokio::test]
async fn a_request_monitors_its_title_once_the_title_arrives() {
    use moss_acquisition::requests::{state, Actor, NewRequest, Requests};
    let env = env().await;
    create_profile(&env.db, "p1").await;
    let shows = library(&env.catalog, KIND_SHOWS).await;
    let films = library(&env.catalog, KIND_MOVIES).await;
    let mut series_meta = moss_catalog::TitleMetadata {
        kind: "series".into(),
        provider: "tmdb".into(),
        provider_id: "10".into(),
        title: "Later".into(),
        ..moss_catalog::TitleMetadata::default()
    };
    env.catalog
        .upsert_title_metadata(&mut series_meta)
        .await
        .unwrap();
    let mut movie_meta = moss_catalog::TitleMetadata {
        kind: "movie".into(),
        provider: "tmdb".into(),
        provider_id: "11".into(),
        title: "Later Film".into(),
        ..moss_catalog::TitleMetadata::default()
    };
    env.catalog
        .upsert_title_metadata(&mut movie_meta)
        .await
        .unwrap();
    let requests = Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        moss_platform::background::Background::new(),
        moss_acquisition::poll::PollWaker::default(),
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
        .link_metadata(moss_catalog::OWNER_SERIES, &series.id, &series_meta.id, &[])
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
        env.catalog.delete_movie(&id, &[], "admin").await.unwrap();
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
        .link_metadata(moss_catalog::OWNER_MOVIE, &movie.id, &movie_meta.id, &[])
        .await
        .unwrap();
    let settings = titles
        .settings(super::store::Kind::Movie, &movie.id)
        .await
        .unwrap();
    assert!(settings.monitored);
}

// --- requests --------------------------------------------------------------

async fn link_metadata(env: &Env, table: &str, id: &str, kind: &str, provider_id: &str) -> String {
    let mut title = moss_catalog::TitleMetadata {
        kind: kind.to_string(),
        provider: "tmdb".into(),
        provider_id: provider_id.into(),
        title: "Asked".into(),
        ..moss_catalog::TitleMetadata::default()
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

// --- request options (T8) ---------------------------------------------------

/// A show (see [`show`]) linked to a guide row, and requests over the
/// catalog.
async fn requested_show(env: &Env) -> (Show, String, moss_acquisition::requests::Requests) {
    create_profile(&env.db, "p1").await;
    let show = show(&env.catalog).await;
    let meta = link_metadata(env, "series", &show.series.id, "series", "1").await;
    let requests = moss_acquisition::requests::Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        moss_platform::background::Background::new(),
        moss_acquisition::poll::PollWaker::default(),
    );
    (show, meta, requests)
}

const T8_ADMIN: moss_acquisition::requests::Actor = moss_acquisition::requests::Actor {
    id: String::new(),
    is_admin: true,
};

fn series_request(
    meta: &str,
    library: &str,
    seasons: &[u32],
    options: moss_acquisition::requests::TitleOptions,
) -> moss_acquisition::requests::NewRequest {
    moss_acquisition::requests::NewRequest {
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
    use moss_acquisition::requests::{state, TitleOptions};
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
async fn a_series_request_with_no_seasons_takes_every_guide_season_but_the_specials() {
    let env = env().await;
    let (show, meta, requests) = requested_show(&env).await;
    let season = |number: i64, episodes: i64| moss_catalog::GuideSeason {
        number,
        episode_count: episodes,
        episodes: (1..=episodes)
            .map(|n| moss_catalog::GuideEpisode {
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
            moss_acquisition::requests::NewRequest {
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

// --- delete ------------------------------------------------------------------

// --- the title folder ------------------------------------------------------
