//! `GET /api/v1/titles/{id}/acquisition`: a title's open requests and
//! downloads, against the real catalog and a fake SABnzbd.

use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::grab::{GrabRecord, GrabStore};
use super::http::Handler;
use super::requests::{RequestRecord, RequestStore, Requests, TitleOptions};
use crate::admin::acquisition::model::{ClientSettings, IndexerSettings};
use crate::admin::acquisition::store::Store as ClientStore;
use crate::mock::http::{closed_port, ok, FakeHttp, Seen};
use crate::platform::api;
use crate::platform::db::{dbtest, Db};
use crate::platform::identity::{with_user, User};
use crate::platform::secrets::Secret;
use crate::release::Protocol;
use crate::timestamp::Timestamp;

/// A SABnzbd that downloads `nzo_1` and lists nothing else.
fn sab(seen: &Seen) -> crate::mock::http::Reply {
    match seen.q("mode") {
        "queue" => ok(r#"{"queue": {"paused": false, "slots": [
            {"nzo_id": "nzo_1", "filename": "Show.S02", "cat": "kownip", "status": "Downloading",
             "mb": "2048", "mbleft": "512", "timeleft": "0:02:00"}]}}"#),
        "history" => ok(r#"{"history": {"slots": []}}"#),
        _ => ok("{}"),
    }
}

async fn exec(db: &Db, sql: &str) {
    db.query(sql).execute(db).await.unwrap();
}

struct Setup {
    app: axum::Router,
    db: dbtest::TestDb,
    _fake: FakeHttp,
}

fn client(name: &str, port: u16) -> ClientSettings {
    ClientSettings {
        name: name.into(),
        kind: "sabnzbd".into(),
        host: "127.0.0.1".into(),
        port,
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
    }
}

/// A film (catalog `mv1`, guide `tm-film`, TMDB 603) and a show (catalog
/// `sr1`, guide `tm-show`, TVDB 121361 on the catalog row), three users,
/// an indexer and two clients: `c1` answers, `c2` cannot be reached.
async fn setup() -> Setup {
    let db = dbtest::open_test_db().await;
    let d = db.db().clone();
    for sql in [
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lm', 'Films', 'movies', '/films', 0)",
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('ls', 'Shows', 'shows', '/shows', 0)",
        "INSERT INTO titles_metadata (id, kind, provider, provider_id, title, fetched_at) VALUES ('tm-film', 'movie', 'tmdb', '603', 'The Matrix', 0)",
        "INSERT INTO titles_metadata (id, kind, provider, provider_id, title, fetched_at) VALUES ('tm-show', 'series', 'tmdb', '1399', 'The Show', 0)",
        "INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at, metadata_id) VALUES ('mv1', 'lm', 'The Matrix', 'matrix', 1, 1, 'tm-film')",
        "INSERT INTO series (id, library_id, title, sort_title, added_at, updated_at, metadata_id) VALUES ('sr1', 'ls', 'The Show', 'show', 1, 1, 'tm-show')",
        "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('series', 'sr1', 'tvdb', '121361')",
        "INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES ('u-admin', 'admin', 'Admin', 0, 0)",
        "INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES ('u-bob', 'bob', 'Bob', 0, 0)",
        "INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES ('u-eve', 'eve', 'Eve', 0, 0)",
    ] {
        exec(&d, sql).await;
    }
    let fake = FakeHttp::start(sab).await;
    let clients = ClientStore::new(d.clone());
    let indexer: IndexerSettings = IndexerSettings {
        name: "Feed".into(),
        kind: "newznab".into(),
        base_url: fake.url(),
        api_path: "/api".into(),
        categories: vec![5000],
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
    };
    clients
        .create_indexer("i1", &indexer, &Secret::new("k"), Timestamp::now())
        .await
        .unwrap();
    clients
        .create_client(
            "c1",
            &client("SAB", fake.port),
            &Secret::new("k"),
            Timestamp::now(),
        )
        .await
        .unwrap();
    clients
        .create_client(
            "c2",
            &client("Down", closed_port().await),
            &Secret::new("k"),
            Timestamp::now(),
        )
        .await
        .unwrap();
    let catalog = Arc::new(crate::catalog::Store::new(d.clone()));
    let requests = Arc::new(Requests::from_db(d, catalog));
    let mut mux = api::Mux::new();
    Handler::new(requests).routes(&mut mux);
    Setup {
        app: mux.router(),
        db,
        _fake: fake,
    }
}

async fn get(app: &axum::Router, uri: &str, user: &str, is_admin: bool) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    with_user(
        request.extensions_mut(),
        User {
            id: user.into(),
            username: user.into(),
            display_name: user.into(),
            is_admin,
        },
    );
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn request(id: &str, user: &str, metadata_id: &str, season: Option<u32>) -> RequestRecord {
    RequestRecord {
        id: id.into(),
        user_id: user.into(),
        metadata_id: metadata_id.into(),
        kind: if season.is_some() { "episode" } else { "movie" }.into(),
        library_id: if season.is_some() { "ls" } else { "lm" }.into(),
        profile_id: "p1".into(),
        season,
        episodes: Vec::new(),
        state: "wanted".into(),
        reason: None,
        grab_id: None,
        approved_by: None,
        searched_at: None,
        created_at: Timestamp(1_700_000_000_000),
        updated_at: Timestamp(1_700_000_000_000),
        options: TitleOptions::default(),
    }
}

fn grab(id: &str, client: &str, item: &str, target: Value) -> GrabRecord {
    GrabRecord {
        id: id.into(),
        client_id: Some(client.into()),
        client_name: if client == "c1" { "SAB" } else { "Down" }.into(),
        client_item_id: item.into(),
        protocol: Protocol::Usenet,
        indexer_id: Some("i1".into()),
        release_title: format!("Release.{id}"),
        guid: format!("guid-{id}"),
        info_hash: None,
        size: Some(1000),
        quality: Some("webdl1080p".into()),
        target: Some(target),
        state: "downloading".into(),
        message: None,
        created_at: Timestamp(1_700_000_100_000),
        updated_at: Timestamp(1_700_000_100_000),
    }
}

fn episode_target(tvdb_id: u32, season: u32, episodes: &[u32]) -> Value {
    let episodes: Vec<Value> = episodes.iter().map(|n| json!({"number": n})).collect();
    json!({"kind": "episode", "library_id": "ls", "title": "The Show",
           "tvdb_id": tvdb_id, "season": season, "episodes": episodes})
}

/// The `(season, episodes, request id, grab id)` of each item.
fn shape(body: &Value) -> Vec<(Value, Value, Value, Value)> {
    body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["season"].clone(),
                i["episodes"].clone(),
                i["request"]["id"].clone(),
                i["grab"]["id"].clone(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_show_lists_requests_and_downloads_in_order() {
    let s = setup().await;
    let requests = RequestStore::new(s.db.db().clone());
    let grabs = GrabStore::new(s.db.db().clone());

    // Season 2: Bob's request with its open download.
    grabs
        .insert(&grab("g1", "c1", "NZO_1", episode_target(121361, 2, &[])))
        .await
        .unwrap();
    let mut r = request("r1", "u-bob", "tm-show", Some(2));
    r.state = "grabbed".into();
    r.grab_id = Some("g1".into());
    r.searched_at = Some(Timestamp(1_700_000_050_000));
    requests.insert(&r).await.unwrap();
    // Season 1: Eve asks for episodes 3 and 1, Bob for the whole season.
    let mut r = request("r2", "u-eve", "tm-show", Some(1));
    r.episodes = vec![3, 1];
    requests.insert(&r).await.unwrap();
    let mut r = request("r3", "u-bob", "tm-show", Some(1));
    r.state = "pending".into();
    requests.insert(&r).await.unwrap();
    // A closed request is not listed.
    let mut r = request("r4", "u-bob", "tm-show", Some(3));
    r.state = "available".into();
    requests.insert(&r).await.unwrap();
    // A download with no request, matched by the TVDB id.
    grabs
        .insert(&grab(
            "g2",
            "c1",
            "nzo_2",
            episode_target(121361, 1, &[6, 5]),
        ))
        .await
        .unwrap();
    // Not listed: another show, a film with the same id, a closed download.
    grabs
        .insert(&grab("g3", "c1", "nzo_3", episode_target(999, 1, &[1])))
        .await
        .unwrap();
    grabs
        .insert(&grab(
            "g4",
            "c1",
            "nzo_4",
            json!({"kind": "movie", "library_id": "lm", "title": "X", "tmdb_id": 1399}),
        ))
        .await
        .unwrap();
    let mut closed = grab("g5", "c1", "nzo_5", episode_target(121361, 1, &[2]));
    closed.state = "imported".into();
    grabs.insert(&closed).await.unwrap();

    let (status, body) = get(&s.app, "/api/v1/titles/sr1/acquisition", "u-admin", true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        shape(&body),
        vec![
            (json!(1), json!([]), json!("r3"), Value::Null),
            (json!(1), json!([1, 3]), json!("r2"), Value::Null),
            (json!(1), json!([5, 6]), Value::Null, json!("g2")),
            (json!(2), json!([]), json!("r1"), json!("g1")),
        ],
        "{body}"
    );
    let season_2 = &body["items"][3];
    assert_eq!(
        season_2["request"],
        json!({"id": "r1", "state": "grabbed", "user_id": "u-bob", "requested_by": "Bob",
               "mine": false, "created_at": Timestamp(1_700_000_000_000),
               "searched_at": Timestamp(1_700_000_050_000)})
    );
    let g1 = &season_2["grab"];
    assert_eq!(g1["state"], "downloading");
    assert_eq!(g1["release_title"], "Release.g1");
    assert_eq!(g1["indexer_name"], "Feed");
    assert_eq!(g1["client_name"], "SAB");
    assert_eq!(g1["protocol"], "usenet");
    assert_eq!(g1["size"], 1000);
    assert_eq!(g1["quality"], "webdl1080p");
    assert_eq!(g1["client_error"], Value::Null);
    assert_eq!(g1["can_pause"], true);
    assert_eq!(
        g1["live"],
        json!({"status": "downloading", "total_bytes": 2048u64 * 1024 * 1024,
               "remaining_bytes": 512u64 * 1024 * 1024, "eta_seconds": 120,
               "message": null, "seeding": false}),
        "the client's id matches in any case"
    );
    // The client does not list g2.
    let g2 = &body["items"][2]["grab"];
    assert_eq!(g2["live"], Value::Null);
    assert_eq!(g2["client_error"], Value::Null);
    assert_eq!(body["items"][2]["request"], Value::Null);

    // The guide id gives the same items.
    let (_, by_metadata) = get(
        &s.app,
        "/api/v1/titles/tm-show/acquisition",
        "u-admin",
        true,
    )
    .await;
    assert_eq!(shape(&by_metadata), shape(&body));

    // Bob sees only his own requests, and no download without a request.
    let (status, body) = get(&s.app, "/api/v1/titles/sr1/acquisition", "u-bob", false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        shape(&body),
        vec![
            (json!(1), json!([]), json!("r3"), Value::Null),
            (json!(2), json!([]), json!("r1"), json!("g1")),
        ]
    );
    assert_eq!(body["items"][0]["request"]["mine"], true);
    assert_eq!(body["items"][0]["request"]["requested_by"], "Bob");
    assert!(!body.to_string().contains("Eve"), "{body}");

    // A user with no request sees nothing.
    let (_, body) = get(&s.app, "/api/v1/titles/sr1/acquisition", "u-zoe", false).await;
    assert_eq!(body, json!({"items": []}));
}

#[tokio::test]
async fn a_film_lists_its_request_and_a_download_matched_by_tmdb() {
    let s = setup().await;
    let requests = RequestStore::new(s.db.db().clone());
    let grabs = GrabStore::new(s.db.db().clone());
    requests
        .insert(&request("rf", "u-eve", "tm-film", None))
        .await
        .unwrap();
    // On the client that cannot be reached.
    grabs
        .insert(&grab(
            "gf",
            "c2",
            "nzo_9",
            json!({"kind": "movie", "library_id": "lm", "title": "The Matrix", "tmdb_id": 603}),
        ))
        .await
        .unwrap();

    let (status, body) = get(&s.app, "/api/v1/titles/mv1/acquisition", "u-admin", true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        shape(&body),
        vec![
            (Value::Null, json!([]), json!("rf"), Value::Null),
            (Value::Null, json!([]), Value::Null, json!("gf")),
        ]
    );
    let gf = &body["items"][1]["grab"];
    assert_eq!(gf["live"], Value::Null);
    assert!(gf["client_error"].is_string(), "{body}");
    assert_eq!(gf["can_pause"], true);
    assert_eq!(body["items"][0]["request"]["requested_by"], "Eve");
    assert_eq!(body["items"][0]["request"]["mine"], false);
}

#[tokio::test]
async fn an_unknown_title_is_not_found() {
    let s = setup().await;
    let (status, body) = get(&s.app, "/api/v1/titles/nope/acquisition", "u-bob", false).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
    assert_eq!(body["error"]["details"]["resource"], "title");
}
