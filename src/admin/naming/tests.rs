use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::plan::{self, Proposal, Status};
use super::*;
use crate::acquisition::naming::Store;
use crate::catalog::tests as fixtures;
use crate::catalog::{Library, Store as Catalog};
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};

const ADMIN: Option<bool> = Some(true);

struct Env {
    app: axum::Router,
    catalog: Arc<Catalog>,
    quality: crate::acquisition::quality::Store,
    root: tempfile::TempDir,
    _db: dbtest::TestDb,
}

async fn env() -> Env {
    let (catalog, db) = fixtures::store().await;
    let quality = crate::acquisition::quality::Store::new(db.db().clone());
    let handler = Handler::new(
        Store::new(db.db().clone()),
        quality.clone(),
        Arc::clone(&catalog),
    );
    let mut mux = api::Mux::new();
    handler.routes(&mut mux);
    Env {
        app: mux.router(),
        catalog,
        quality,
        root: tempfile::tempdir().unwrap(),
        _db: db,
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

fn write(root: &Path, rel: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, [b'x'; 100]).unwrap();
}

fn exists(root: &Path, rel: &str) -> bool {
    root.join(rel).exists()
}

impl Env {
    /// A library of `kind` whose root is the temp folder.
    async fn library(&self, kind: &str) -> Library {
        let mut library = Library {
            name: "Lib".into(),
            kind: kind.into(),
            root_path: self.root.path().to_string_lossy().into_owned(),
            ..Library::default()
        };
        self.catalog.create_library(&mut library).await.unwrap();
        library
    }

    /// A movie with one file on disk and in the catalog.
    async fn film(
        &self,
        library: &Library,
        title: &str,
        year: i64,
        rel: &str,
    ) -> crate::catalog::VideoFile {
        write(self.root.path(), rel);
        let movie = fixtures::movie(&self.catalog, library, title, year).await;
        fixtures::file(&self.catalog, library, &movie, rel).await
    }
}

fn preview_uri(library: &Library) -> String {
    format!("/api/v1/admin/libraries/{}/rename-preview", library.id)
}

fn rename_uri(library: &Library) -> String {
    format!("/api/v1/admin/libraries/{}/rename", library.id)
}

#[tokio::test]
async fn the_routes_need_an_administrator() {
    let env = env().await;
    for (method, uri) in [
        (Method::GET, "/api/v1/admin/naming"),
        (Method::PUT, "/api/v1/admin/naming"),
        (Method::POST, "/api/v1/admin/naming/test"),
        (Method::POST, "/api/v1/admin/libraries/x/rename-preview"),
        (Method::POST, "/api/v1/admin/libraries/x/rename"),
    ] {
        let (status, _) = call(&env.app, method.clone(), uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        let (status, _) = call(&env.app, method.clone(), uri, None, Some(false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
    }
}

#[tokio::test]
async fn the_defaults_are_the_apps_defaults() {
    let env = env().await;
    let (status, body) = call(&env.app, Method::GET, "/api/v1/admin/naming", None, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["movie_file"],
        "{Movie Title} ({Release Year}) {Quality Full}"
    );
    assert_eq!(
        body["standard_episode"],
        "{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}"
    );
    assert_eq!(body["season_folder"], "Season {season}");
    assert_eq!(body["colon"], "smart");
    assert_eq!(body["multi_episode"], "prefixed_range");
    assert!(body["tokens"]["movie_file"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t == "Quality Title"));
}

#[tokio::test]
async fn a_saved_config_is_read_back_and_a_bad_one_is_refused() {
    let env = env().await;
    let (_, mut config) = call(&env.app, Method::GET, "/api/v1/admin/naming", None, ADMIN).await;
    config.as_object_mut().unwrap().remove("tokens");
    config["movie_file"] = json!("{Movie Title} [{Release Year}] {Quality Title}");
    config["colon"] = json!({"custom": "~"});
    let (status, _) = call(
        &env.app,
        Method::PUT,
        "/api/v1/admin/naming",
        Some(config),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = call(&env.app, Method::GET, "/api/v1/admin/naming", None, ADMIN).await;
    assert_eq!(
        body["movie_file"],
        "{Movie Title} [{Release Year}] {Quality Title}"
    );
    assert_eq!(body["colon"], json!({"custom": "~"}));

    // Each refusal is a 400 with the apps' message and the field.
    for (field, value, message) in [
        (
            "movie_file",
            "{Quality Full}",
            "Must contain either movie title and release year OR Original Title/Filename",
        ),
        (
            "standard_episode",
            "{Series Title}",
            "Must contain season and episode numbers OR Original Title",
        ),
        ("season_folder", "Season", "Must contain season number"),
        ("series_folder", "Shows", "Must contain series title"),
        (
            "movie_file",
            "{Movie Title} ({Release Year}) {Nonsense}",
            "Unknown token",
        ),
    ] {
        let (_, mut bad) = call(&env.app, Method::GET, "/api/v1/admin/naming", None, ADMIN).await;
        bad.as_object_mut().unwrap().remove("tokens");
        bad[field] = json!(value);
        let (status, body) = call(
            &env.app,
            Method::PUT,
            "/api/v1/admin/naming",
            Some(bad),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field} = {value}");
        assert_eq!(body["error"]["code"], "invalid_naming");
        let list = body["error"]["details"]["violations"].as_array().unwrap();
        assert!(
            list.iter()
                .any(|v| v["field"] == field && v["message"].as_str().unwrap().contains(message)),
            "{field}: {list:?}"
        );
    }
    // Nothing bad was saved.
    let (_, body) = call(&env.app, Method::GET, "/api/v1/admin/naming", None, ADMIN).await;
    assert_eq!(
        body["movie_file"],
        "{Movie Title} [{Release Year}] {Quality Title}"
    );
}

#[tokio::test]
async fn the_test_route_makes_sample_names_without_touching_anything() {
    let env = env().await;
    let (status, body) = call(
        &env.app,
        Method::POST,
        "/api/v1/admin/naming/test",
        Some(json!({})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["movie_file"],
        "The Movie Title (2010) Bluray-1080p Proper"
    );
    assert_eq!(body["movie_folder"], "The Movie Title (2010)");
    assert_eq!(body["series_folder"], "The Series Title! (2010)");
    assert_eq!(body["season_folder"], "Season 1");
    assert_eq!(
        body["episode_file"],
        "The Series Title! (2010) - S01E01 - Episode Title (1) HDTV-720p Proper"
    );

    // A config in the body is tried without being saved.
    let mut config = moss_release::naming::Config {
        movie_file: "{Movie Title} ({Release Year}) {MediaInfo Full} {Release Group}".into(),
        ..moss_release::naming::Config::default()
    };
    let (_, body) = call(
        &env.app,
        Method::POST,
        "/api/v1/admin/naming/test",
        Some(json!({"config": config})),
        ADMIN,
    )
    .await;
    assert_eq!(
        body["movie_file"],
        "The Movie Title (2010) x264 DTS-HD MA [EN+ES] RlsGrp"
    );
    let (_, saved) = call(&env.app, Method::GET, "/api/v1/admin/naming", None, ADMIN).await;
    assert_eq!(
        saved["movie_file"],
        "{Movie Title} ({Release Year}) {Quality Full}"
    );

    // A config that breaks a rule is refused here too.
    config.movie_file = "{Quality Full}".into();
    let (status, _) = call(
        &env.app,
        Method::POST,
        "/api/v1/admin/naming/test",
        Some(json!({"config": config})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_test_route_names_a_real_movie_and_a_real_episode() {
    let env = env().await;
    let films = env.library("movies").await;
    let file = env
        .film(&films, "Heat", 1995, "Heat.1995.1080p.BluRay.x264-GRP.mkv")
        .await;
    let (status, body) = call(
        &env.app,
        Method::POST,
        "/api/v1/admin/naming/test",
        Some(json!({"movie_id": file.owner_id})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["movie_file"], "Heat (1995) Bluray-1080p");
    assert_eq!(body["movie_folder"], "Heat (1995)");

    let shows = env.library("shows").await;
    let series = fixtures::series(&env.catalog, &shows, "Fargo", 2014).await;
    let season = fixtures::season(&env.catalog, &series, 2).await;
    let episode = fixtures::episode(&env.catalog, &season, 3, "Fear and Trembling").await;
    fixtures::episode_file(
        &env.catalog,
        &shows,
        &episode,
        "Fargo/S02/e3.WEB-DL.1080p.mkv",
    )
    .await;
    let (_, body) = call(
        &env.app,
        Method::POST,
        "/api/v1/admin/naming/test",
        Some(json!({"episode_id": episode.id})),
        ADMIN,
    )
    .await;
    assert_eq!(
        body["episode_file"],
        "Fargo - S02E03 - Fear and Trembling WEBDL-1080p"
    );
    assert_eq!(body["series_folder"], "Fargo");
    assert_eq!(body["season_folder"], "Season 2");

    let (status, _) = call(
        &env.app,
        Method::POST,
        "/api/v1/admin/naming/test",
        Some(json!({"movie_id": "nope"})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_quality_title_and_an_included_format_reach_the_name() {
    let env = env().await;
    env.quality
        .set_title(moss_release::Quality::Bluray1080p, "Blu-ray 1080p")
        .await
        .unwrap();
    for (id, name, include) in [("f1", "Group Tag", true), ("f2", "Hidden", false)] {
        let format: CustomFormat = serde_json::from_value(json!({
            "name": name,
            "conditions": [{"type": "group", "pattern": "^GRP$"}],
            "include_in_name": include,
        }))
        .unwrap();
        env.quality
            .create_format(id, &format, Timestamp::now())
            .await
            .unwrap();
    }
    let (_, mut config) = call(&env.app, Method::GET, "/api/v1/admin/naming", None, ADMIN).await;
    config.as_object_mut().unwrap().remove("tokens");
    config["movie_file"] = json!("{Movie Title} ({Release Year}) {Quality Title} {Custom Formats}");
    call(
        &env.app,
        Method::PUT,
        "/api/v1/admin/naming",
        Some(config),
        ADMIN,
    )
    .await;
    let films = env.library("movies").await;
    let file = env
        .film(&films, "Heat", 1995, "Heat.1995.1080p.BluRay.x264-GRP.mkv")
        .await;
    let (_, body) = call(
        &env.app,
        Method::POST,
        "/api/v1/admin/naming/test",
        Some(json!({"movie_id": file.owner_id})),
        ADMIN,
    )
    .await;
    // The title is the one set for the quality; only the flagged format shows.
    assert_eq!(body["movie_file"], "Heat (1995) Blu-ray 1080p Group Tag");
}

// --- rename ------------------------------------------------------------

#[tokio::test]
async fn a_preview_refuses_a_body_it_does_not_know() {
    let env = env().await;
    let films = env.library("movies").await;
    let uri = preview_uri(&films);
    let (status, _) = call(&env.app, Method::POST, &uri, None, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    let typo = Some(json!({"folder": true}));
    let (status, _) = call(&env.app, Method::POST, &uri, typo, ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_preview_changes_nothing_and_an_apply_moves_the_file_and_its_row() {
    let env = env().await;
    let films = env.library("movies").await;
    let file = env
        .film(&films, "Heat", 1995, "Heat.1995.1080p.BluRay.x264-GRP.mkv")
        .await;
    write(env.root.path(), "Heat.1995.1080p.BluRay.x264-GRP.en.srt");
    write(env.root.path(), "Heat.1995.1080p.BluRay.x264-GRP.nfo");
    write(env.root.path(), "Other.mkv");

    let (status, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&films),
        Some(json!({})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["counts"]["move"], 1);
    let item = &preview["items"][0];
    assert_eq!(item["status"], "move");
    assert_eq!(item["from"], "Heat.1995.1080p.BluRay.x264-GRP.mkv");
    assert_eq!(item["to"], "Heat (1995) Bluray-1080p.mkv");
    let extras: Vec<_> = item["extras"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["to"].as_str().unwrap())
        .collect();
    assert_eq!(
        extras,
        [
            "Heat (1995) Bluray-1080p.en.srt",
            "Heat (1995) Bluray-1080p.nfo"
        ]
    );

    // Nothing changed yet.
    assert!(exists(
        env.root.path(),
        "Heat.1995.1080p.BluRay.x264-GRP.mkv"
    ));
    assert!(!exists(env.root.path(), "Heat (1995) Bluray-1080p.mkv"));
    let row = env.catalog.get_video_file(&file.id).await.unwrap();
    assert_eq!(row.rel_path, "Heat.1995.1080p.BluRay.x264-GRP.mkv");

    let plan_id = preview["plan_id"].as_str().unwrap();
    let (status, done) = call(
        &env.app,
        Method::POST,
        &rename_uri(&films),
        Some(json!({"plan_id": plan_id})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["moved"], 1);
    assert!(exists(env.root.path(), "Heat (1995) Bluray-1080p.mkv"));
    assert!(exists(env.root.path(), "Heat (1995) Bluray-1080p.en.srt"));
    assert!(exists(env.root.path(), "Heat (1995) Bluray-1080p.nfo"));
    assert!(!exists(
        env.root.path(),
        "Heat.1995.1080p.BluRay.x264-GRP.mkv"
    ));
    assert!(exists(env.root.path(), "Other.mkv"));
    // The same file id now points at the new path.
    let row = env.catalog.get_video_file(&file.id).await.unwrap();
    assert_eq!(row.rel_path, "Heat (1995) Bluray-1080p.mkv");

    // A plan is used once.
    let (status, _) = call(
        &env.app,
        Method::POST,
        &rename_uri(&films),
        Some(json!({"plan_id": plan_id})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A second preview has nothing left to do.
    let (_, again) = call(
        &env.app,
        Method::POST,
        &preview_uri(&films),
        Some(json!({})),
        ADMIN,
    )
    .await;
    assert_eq!(again["counts"]["move"], 0);
    assert_eq!(again["counts"]["unchanged"], 1);
    assert!(again["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn folders_move_files_into_the_folder_formats_and_empty_folders_go() {
    let env = env().await;
    let films = env.library("movies").await;
    env.film(
        &films,
        "Heat",
        1995,
        "old/Heat.1995.1080p.BluRay.x264-GRP.mkv",
    )
    .await;
    let (_, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&films),
        Some(json!({"folders": true})),
        ADMIN,
    )
    .await;
    assert_eq!(
        preview["items"][0]["to"],
        "Heat (1995)/Heat (1995) Bluray-1080p.mkv"
    );
    let plan_id = preview["plan_id"].as_str().unwrap();
    call(
        &env.app,
        Method::POST,
        &rename_uri(&films),
        Some(json!({"plan_id": plan_id})),
        ADMIN,
    )
    .await;
    assert!(exists(
        env.root.path(),
        "Heat (1995)/Heat (1995) Bluray-1080p.mkv"
    ));
    assert!(
        !exists(env.root.path(), "old"),
        "the emptied folder is removed"
    );
}

#[tokio::test]
async fn episodes_are_renamed_and_the_season_folder_is_used_on_request() {
    let env = env().await;
    let shows = env.library("shows").await;
    let series = fixtures::series(&env.catalog, &shows, "Fargo", 2014).await;
    let season = fixtures::season(&env.catalog, &series, 2).await;
    let one = fixtures::episode(&env.catalog, &season, 1, "Waiting for Dutch").await;
    let two = fixtures::episode(&env.catalog, &season, 2, "Before the Law").await;
    for (episode, rel) in [
        (&one, "Fargo/S02E01.720p.HDTV.x264-GRP.mkv"),
        (&two, "Fargo/S02E02.720p.HDTV.x264-GRP.mkv"),
    ] {
        write(env.root.path(), rel);
        fixtures::episode_file(&env.catalog, &shows, episode, rel).await;
    }
    let (_, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&shows),
        Some(json!({})),
        ADMIN,
    )
    .await;
    let mut targets: Vec<_> = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["to"].as_str().unwrap().to_string())
        .collect();
    targets.sort();
    assert_eq!(
        targets,
        [
            "Fargo/Fargo - S02E01 - Waiting for Dutch HDTV-720p.mkv",
            "Fargo/Fargo - S02E02 - Before the Law HDTV-720p.mkv",
        ]
    );
    let (_, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&shows),
        Some(json!({"folders": true})),
        ADMIN,
    )
    .await;
    assert!(preview["items"].as_array().unwrap().iter().all(|i| i["to"]
        .as_str()
        .unwrap()
        .starts_with("Fargo/Season 2/Fargo - S02E0")));
}

#[tokio::test]
async fn a_name_that_is_taken_is_a_collision_and_nothing_is_overwritten() {
    let env = env().await;
    let films = env.library("movies").await;
    env.film(
        &films,
        "Heat",
        1995,
        "a/Heat.1995.1080p.BluRay.x264-GRP.mkv",
    )
    .await;
    env.film(
        &films,
        "Heat",
        1995,
        "b/Heat.1995.1080p.BluRay.x264-OTHER.mkv",
    )
    .await;
    // A file already sits at the new name of the third.
    env.film(&films, "Ronin", 1998, "Ronin.1998.720p.BluRay.x264-GRP.mkv")
        .await;
    write(env.root.path(), "Ronin (1998) Bluray-720p.mkv");
    let (_, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&films),
        Some(json!({"folders": false})),
        ADMIN,
    )
    .await;
    let statuses: Vec<_> = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["from"].as_str().unwrap().to_string(),
                i["status"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    // a/ and b/ differ in folder, so both move; the Ronin target is taken.
    assert!(statuses.contains(&(
        "a/Heat.1995.1080p.BluRay.x264-GRP.mkv".into(),
        "move".into()
    )));
    assert!(statuses.contains(&(
        "b/Heat.1995.1080p.BluRay.x264-OTHER.mkv".into(),
        "move".into()
    )));
    assert!(statuses.contains(&(
        "Ronin.1998.720p.BluRay.x264-GRP.mkv".into(),
        "collision".into()
    )));
    assert_eq!(preview["counts"]["collision"], 1);
    let plan_id = preview["plan_id"].as_str().unwrap();
    let (_, done) = call(
        &env.app,
        Method::POST,
        &rename_uri(&films),
        Some(json!({"plan_id": plan_id})),
        ADMIN,
    )
    .await;
    assert_eq!(done["moved"], 2);
    assert!(exists(
        env.root.path(),
        "Ronin.1998.720p.BluRay.x264-GRP.mkv"
    ));
}

#[tokio::test]
async fn two_files_with_one_new_name_collide_in_the_plan() {
    let env = env().await;
    let films = env.library("movies").await;
    // Two copies of one movie in one folder, both named to the same thing.
    let movie = fixtures::movie(&env.catalog, &films, "Heat", 1995).await;
    for rel in [
        "Heat.1995.1080p.BluRay.x264-AAA.mkv",
        "Heat.1995.1080p.BluRay.x264-BBB.mkv",
    ] {
        write(env.root.path(), rel);
        fixtures::file(&env.catalog, &films, &movie, rel).await;
    }
    let (_, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&films),
        Some(json!({})),
        ADMIN,
    )
    .await;
    assert_eq!(preview["counts"]["move"], 1);
    assert_eq!(preview["counts"]["collision"], 1);
}

#[tokio::test]
async fn a_file_that_changed_after_the_preview_is_left_alone() {
    let env = env().await;
    let films = env.library("movies").await;
    let file = env
        .film(&films, "Heat", 1995, "Heat.1995.1080p.BluRay.x264-GRP.mkv")
        .await;
    let (_, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&films),
        Some(json!({})),
        ADMIN,
    )
    .await;
    std::fs::remove_file(env.root.path().join("Heat.1995.1080p.BluRay.x264-GRP.mkv")).unwrap();
    let plan_id = preview["plan_id"].as_str().unwrap();
    let (_, done) = call(
        &env.app,
        Method::POST,
        &rename_uri(&films),
        Some(json!({"plan_id": plan_id})),
        ADMIN,
    )
    .await;
    assert_eq!(done["moved"], 0);
    assert_eq!(done["changed"], 1);
    let row = env.catalog.get_video_file(&file.id).await.unwrap();
    assert_eq!(row.rel_path, "Heat.1995.1080p.BluRay.x264-GRP.mkv");
}

#[tokio::test]
async fn a_file_whose_size_changed_after_the_preview_is_left_alone() {
    let env = env().await;
    let films = env.library("movies").await;
    let file = env
        .film(&films, "Heat", 1995, "Heat.1995.1080p.BluRay.x264-GRP.mkv")
        .await;
    let (_, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&films),
        Some(json!({})),
        ADMIN,
    )
    .await;
    let path = env.root.path().join("Heat.1995.1080p.BluRay.x264-GRP.mkv");
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend_from_slice(b"more");
    std::fs::write(&path, bytes).unwrap();
    let plan_id = preview["plan_id"].as_str().unwrap();
    let (_, done) = call(
        &env.app,
        Method::POST,
        &rename_uri(&films),
        Some(json!({"plan_id": plan_id})),
        ADMIN,
    )
    .await;
    assert_eq!(done["moved"], 0);
    assert_eq!(done["changed"], 1);
    assert!(path.exists());
    let row = env.catalog.get_video_file(&file.id).await.unwrap();
    assert_eq!(row.rel_path, "Heat.1995.1080p.BluRay.x264-GRP.mkv");
}

#[tokio::test]
async fn a_plan_belongs_to_its_library_and_unknown_ones_are_refused() {
    let env = env().await;
    let films = env.library("movies").await;
    env.film(&films, "Heat", 1995, "Heat.1995.1080p.BluRay.x264-GRP.mkv")
        .await;
    let (_, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&films),
        Some(json!({})),
        ADMIN,
    )
    .await;
    let plan_id = preview["plan_id"].as_str().unwrap();
    let (status, _) = call(
        &env.app,
        Method::POST,
        "/api/v1/admin/libraries/other/rename",
        Some(json!({"plan_id": plan_id})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        &env.app,
        Method::POST,
        &preview_uri(&Library {
            id: "missing".into(),
            ..Library::default()
        }),
        Some(json!({})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

struct AlwaysBusy;

impl Busy for AlwaysBusy {
    fn busy<'a>(
        &'a self,
        _library_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }
}

#[tokio::test]
async fn a_busy_library_is_not_renamed() {
    let (catalog, db) = fixtures::store().await;
    let handler = Handler::new(
        Store::new(db.db().clone()),
        crate::acquisition::quality::Store::new(db.db().clone()),
        Arc::clone(&catalog),
    )
    .with_busy(Some(Arc::new(AlwaysBusy)));
    let mut mux = api::Mux::new();
    handler.routes(&mut mux);
    let app = mux.router();
    let root = tempfile::tempdir().unwrap();
    let mut library = Library {
        name: "Lib".into(),
        kind: "movies".into(),
        root_path: root.path().to_string_lossy().into_owned(),
        ..Library::default()
    };
    catalog.create_library(&mut library).await.unwrap();
    write(root.path(), "Heat.1995.1080p.BluRay.x264-GRP.mkv");
    let movie = fixtures::movie(&catalog, &library, "Heat", 1995).await;
    fixtures::file(
        &catalog,
        &library,
        &movie,
        "Heat.1995.1080p.BluRay.x264-GRP.mkv",
    )
    .await;
    let (_, preview) = call(
        &app,
        Method::POST,
        &preview_uri(&library),
        Some(json!({})),
        ADMIN,
    )
    .await;
    let (status, body) = call(
        &app,
        Method::POST,
        &rename_uri(&library),
        Some(json!({"plan_id": preview["plan_id"]})),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "library_busy");
    assert!(exists(root.path(), "Heat.1995.1080p.BluRay.x264-GRP.mkv"));
}

// --- the plan rules ----------------------------------------------------

fn proposal(id: &str, from: &str, to: Option<&str>) -> Proposal {
    Proposal {
        file_id: id.into(),
        from: from.into(),
        to: to.map(str::to_string),
    }
}

fn statuses(root: &Path, proposals: Vec<Proposal>) -> Vec<Status> {
    plan::classify(root, proposals, &Limits::default())
        .into_iter()
        .map(|i| i.status)
        .collect()
}

#[test]
fn the_classifier_judges_each_kind_of_target() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "taken.mkv");
    let long = format!("{}.mkv", "x".repeat(256));
    let got = statuses(
        dir.path(),
        vec![
            proposal("1", "a.mkv", Some("a.mkv")),
            proposal("2", "b.mkv", Some("b2.mkv")),
            proposal("3", "c.mkv", None),
            proposal("4", "d.mkv", Some("../outside.mkv")),
            proposal("5", "e.mkv", Some("/abs.mkv")),
            proposal("6", "f.mkv", Some("a//b.mkv")),
            proposal("7", "g.mkv", Some("taken.mkv")),
            proposal("8", "h.mkv", Some(&long)),
            proposal("9", "i.mkv", Some("b2.mkv")),
            proposal("10", "j.mkv", Some("B2.MKV")),
        ],
    );
    assert_eq!(
        got,
        [
            Status::Unchanged,
            Status::Move,
            Status::MissingMetadata,
            Status::Unsafe,
            Status::Unsafe,
            Status::Unsafe,
            Status::Collision,
            Status::TooLong,
            Status::Collision,
            Status::Collision,
        ]
    );
}

#[test]
fn a_target_that_is_another_files_source_is_a_collision() {
    let dir = tempfile::tempdir().unwrap();
    // a goes to b's name while b goes to c: the plan does not chain moves.
    let got = statuses(
        dir.path(),
        vec![
            proposal("1", "a.mkv", Some("b.mkv")),
            proposal("2", "b.mkv", Some("c.mkv")),
        ],
    );
    assert_eq!(got, [Status::Collision, Status::Move]);
}

#[test]
fn extras_follow_only_files_that_start_with_the_video_name() {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "d/Movie.mkv",
        "d/Movie.en.srt",
        "d/Movie.forced.en.ass",
        "d/Movie.nfo",
        "d/Movie 2.srt",
        "d/Movies.srt",
        "d/Movie.txt",
        "d/Other.srt",
    ] {
        write(dir.path(), rel);
    }
    let items = plan::classify(
        dir.path(),
        vec![proposal("1", "d/Movie.mkv", Some("d/New (1999).mkv"))],
        &Limits::default(),
    );
    let extras: Vec<_> = items[0]
        .extras
        .iter()
        .map(|e| (e.from.as_str(), e.to.as_str()))
        .collect();
    assert_eq!(
        extras,
        [
            ("d/Movie.en.srt", "d/New (1999).en.srt"),
            ("d/Movie.forced.en.ass", "d/New (1999).forced.en.ass"),
            ("d/Movie.nfo", "d/New (1999).nfo"),
        ]
    );
}

#[test]
fn move_file_never_replaces_and_stays_inside_the_root() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "a.mkv");
    write(dir.path(), "b.mkv");
    let error = plan::move_file(dir.path(), "a.mkv", "b.mkv").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert!(exists(dir.path(), "a.mkv"));

    // A folder that is a link out of the root is refused.
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
    let error = plan::move_file(dir.path(), "a.mkv", "link/a.mkv").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(exists(dir.path(), "a.mkv"));
    assert!(!exists(outside.path(), "a.mkv"));

    plan::move_file(dir.path(), "a.mkv", "x/y/a.mkv").unwrap();
    assert!(exists(dir.path(), "x/y/a.mkv"));
    assert_eq!(plan::prune_empty(dir.path(), "x/y/a.mkv"), 0);
    std::fs::remove_file(dir.path().join("x/y/a.mkv")).unwrap();
    assert_eq!(plan::prune_empty(dir.path(), "x/y/a.mkv"), 2);
    assert!(!exists(dir.path(), "x"));
}

#[test]
fn a_change_of_case_alone_is_a_move() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "heat.mkv");
    let items = plan::classify(
        dir.path(),
        vec![proposal("1", "heat.mkv", Some("Heat.mkv"))],
        &Limits::default(),
    );
    assert_eq!(items[0].status, Status::Move);
    plan::move_file(dir.path(), "heat.mkv", "Heat.mkv").unwrap();
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["Heat.mkv"]);
}

/// An on-demand file's row holds its stream size, not the marker's size on
/// disk; the apply does not take that difference for a change.
#[tokio::test]
async fn a_marker_with_its_stream_size_is_renamed() {
    let env = env().await;
    let films = env.library("movies").await;
    let rel = "Heat.1995.1080p.BluRay.x264-GRP.kownip-stream";
    let size: u64 = 58_900_000_000;
    let marker = moss_vodengine::storage::stream::Marker::Torrent {
        hash: "abc".into(),
        file: 0,
        size,
        name: "Heat.1995.1080p.BluRay.x264-GRP.mkv".into(),
    };
    std::fs::write(
        env.root.path().join(rel),
        serde_json::to_string(&marker).unwrap(),
    )
    .unwrap();
    let movie = fixtures::movie(&env.catalog, &films, "Heat", 1995).await;
    let mut file = fixtures::file(&env.catalog, &films, &movie, rel).await;
    file.size = size as i64;
    env.catalog
        .save_video_file(&mut file, &mut [])
        .await
        .unwrap();

    let (_, preview) = call(
        &env.app,
        Method::POST,
        &preview_uri(&films),
        Some(json!({})),
        ADMIN,
    )
    .await;
    assert_eq!(preview["counts"]["move"], 1, "{preview}");
    let plan_id = preview["plan_id"].as_str().unwrap();
    let (_, done) = call(
        &env.app,
        Method::POST,
        &rename_uri(&films),
        Some(json!({"plan_id": plan_id})),
        ADMIN,
    )
    .await;
    assert_eq!(done["changed"], 0, "{done}");
    assert_eq!(done["moved"], 1, "{done}");
    assert!(!exists(env.root.path(), rel));
}
