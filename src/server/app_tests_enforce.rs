//! The enforcement tests of `internal/server/enforce_test.go`: what an
//! ungranted library looks like, and that a grant makes it visible.

use http::Method;
use serde_json::{json, Value};

use moss_platform::timestamp::Timestamp;

use super::app_tests::{new_env, strs, Env};

/// One movie library and one shows library, each with an item that has a file
/// and an image, as Go's `catalogFixture` built them.
pub(crate) struct Fixture {
    pub movie_lib: String,
    pub show_lib: String,
    pub movie: String,
    pub series: String,
    pub episode: String,
}

pub(crate) async fn fixture(env: &Env) -> Fixture {
    let store = &env.app.store;
    let movie_lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let show_lib = env.create_library("Shows", moss_catalog::KIND_SHOWS).await;

    let mut movie = moss_catalog::Movie {
        library_id: movie_lib.clone(),
        title: "Heat".to_string(),
        sort_title: "heat".to_string(),
        ..moss_catalog::Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    let mut file = moss_catalog::VideoFile {
        owner_kind: moss_catalog::OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: movie_lib.clone(),
        rel_path: "heat.mkv".to_string(),
        size: 1,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        probed_at: Timestamp(2_000),
        ..moss_catalog::VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");

    let mut series = moss_catalog::Series {
        library_id: show_lib.clone(),
        title: "Show".to_string(),
        sort_title: "show".to_string(),
        ..moss_catalog::Series::default()
    };
    store.create_series(&mut series).await.expect("series");
    let mut season = moss_catalog::Season {
        series_id: series.id.clone(),
        number: 1,
        ..moss_catalog::Season::default()
    };
    store.create_season(&mut season).await.expect("season");
    let mut episode = moss_catalog::Episode {
        series_id: series.id.clone(),
        season_id: season.id.clone(),
        number: 1,
        title: "Pilot".to_string(),
        ..moss_catalog::Episode::default()
    };
    store.save_episode(&mut episode).await.expect("episode");
    let mut episode_file = moss_catalog::VideoFile {
        owner_kind: moss_catalog::OWNER_EPISODE.to_string(),
        owner_id: episode.id.clone(),
        library_id: show_lib.clone(),
        rel_path: "s01e01.mkv".to_string(),
        size: 1,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        probed_at: Timestamp(2_000),
        ..moss_catalog::VideoFile::default()
    };
    store
        .save_video_file(&mut episode_file, &mut [])
        .await
        .expect("episode file");

    let images = std::path::Path::new(&env.app.config.data_dir).join("img");
    std::fs::create_dir_all(&images).expect("image dir");
    std::fs::write(images.join("p.jpg"), b"jpeg").expect("image");
    store
        .replace_images(
            moss_catalog::OWNER_MOVIE,
            &movie.id,
            moss_catalog::IMAGE_POSTER,
            &[moss_catalog::Image {
                file_path: "img/p.jpg".to_string(),
                ..moss_catalog::Image::default()
            }],
        )
        .await
        .expect("movie image");
    store
        .replace_images(
            moss_catalog::OWNER_EPISODE,
            &episode.id,
            moss_catalog::IMAGE_THUMB,
            &[moss_catalog::Image {
                file_path: "img/p.jpg".to_string(),
                ..moss_catalog::Image::default()
            }],
        )
        .await
        .expect("episode image");

    Fixture {
        movie_lib,
        show_lib,
        movie: movie.id,
        series: series.id,
        episode: episode.id,
    }
}

/// The playback request body the fixture uses.
fn playback_body() -> Value {
    json!({"profile": {"protocols": ["hls"], "packagers": ["fmp4", "mpegts"]}})
}

/// The routes a user reaches by an item or library id. Each answers 404
/// `not_found` for an item the user may not see.
fn item_routes(f: &Fixture) -> Vec<(Method, String, Option<Value>)> {
    let progress = json!({"position_ms": 1000, "duration_ms": 10000});
    let get = |path: String| (Method::GET, path, None);
    vec![
        get(format!("/api/v1/libraries/{}", f.movie_lib)),
        get(format!("/api/v1/libraries/{}/titles", f.movie_lib)),
        get(format!("/api/v1/libraries/{}/titles?q=heat", f.movie_lib)),
        get(format!("/api/v1/libraries/{}", f.show_lib)),
        get(format!("/api/v1/libraries/{}/titles", f.show_lib)),
        get(format!("/api/v1/movies/{}", f.movie)),
        get(format!("/api/v1/series/{}", f.series)),
        get(format!("/api/v1/series/{}/episodes", f.series)),
        get(format!("/api/v1/episodes/{}", f.episode)),
        get(format!("/images/movies/{}/poster", f.movie)),
        get(format!("/images/episodes/{}/thumb", f.episode)),
        get(format!("/images/episodes/{}/still", f.episode)),
        (
            Method::POST,
            format!("/api/v1/items/{}/playback", f.movie),
            Some(playback_body()),
        ),
        (
            Method::POST,
            format!("/api/v1/items/{}/playback", f.episode),
            Some(playback_body()),
        ),
        get(format!("/api/v1/items/{}/progress", f.movie)),
        (
            Method::PUT,
            format!("/api/v1/items/{}/progress", f.movie),
            Some(progress.clone()),
        ),
        (
            Method::DELETE,
            format!("/api/v1/items/{}/progress", f.movie),
            None,
        ),
        (
            Method::PUT,
            format!("/api/v1/items/{}/progress", f.episode),
            Some(progress),
        ),
    ]
}

async fn grant(env: &Env, library: &str, roles: Vec<String>, users: Vec<String>) {
    let (status, body, _) = env
        .call(
            Method::PUT,
            &format!("/api/v1/admin/libraries/{library}/access"),
            Some(json!({"role_ids": roles, "user_ids": users})),
        )
        .await;
    assert_eq!(status, 200, "grant: {body}");
}

/// `TestUngrantedLibrariesLookMissing`.
#[tokio::test]
async fn ungranted_libraries_look_missing() {
    let mut env = new_env().await;
    let f = fixture(&env).await;
    let token = env.sign_in("viewer", false).await;

    // An id that names nothing, for comparing the 404 body.
    let (_, missing, _) = env
        .call_with(Some(&token), Method::GET, "/api/v1/movies/ghost", None)
        .await;
    assert_eq!(
        missing["error"]["code"].as_str(),
        Some("not_found"),
        "{missing}"
    );

    for (method, path, body) in item_routes(&f) {
        let (status, response, _) = env
            .call_with(Some(&token), method.clone(), &path, body)
            .await;
        assert_eq!(status, 404, "{method} {path} = {response}");
        assert_eq!(
            response["error"]["code"].as_str(),
            Some("not_found"),
            "{method} {path}"
        );
    }

    let (_, list, _) = env
        .call_with(Some(&token), Method::GET, "/api/v1/libraries", None)
        .await;
    assert_eq!(
        list["items"].as_array().map(Vec::len),
        Some(0),
        "an ungranted user sees libraries: {list}"
    );
    let (_, list, _) = env.call(Method::GET, "/api/v1/libraries", None).await;
    assert_eq!(list["items"].as_array().map(Vec::len), Some(2), "{list}");
}

/// `TestNoExistenceLeak`.
#[tokio::test]
async fn no_existence_leak() {
    let mut env = new_env().await;
    let f = fixture(&env).await;
    let token = env.sign_in("viewer", false).await;

    for (hidden, ghost) in [
        (
            format!("/api/v1/movies/{}", f.movie),
            "/api/v1/movies/ghost".to_string(),
        ),
        (
            format!("/api/v1/series/{}", f.series),
            "/api/v1/series/ghost".to_string(),
        ),
        (
            format!("/api/v1/series/{}/episodes", f.series),
            "/api/v1/series/ghost/episodes".to_string(),
        ),
        (
            format!("/api/v1/episodes/{}", f.episode),
            "/api/v1/episodes/ghost".to_string(),
        ),
        (
            format!("/api/v1/libraries/{}", f.movie_lib),
            "/api/v1/libraries/ghost".to_string(),
        ),
        (
            format!("/api/v1/libraries/{}/titles", f.movie_lib),
            "/api/v1/libraries/ghost/titles".to_string(),
        ),
        (
            format!("/images/movies/{}/poster", f.movie),
            "/images/movies/ghost/poster".to_string(),
        ),
    ] {
        let (s1, b1, _) = env
            .call_with(Some(&token), Method::GET, &hidden, None)
            .await;
        let (s2, b2, _) = env.call_with(Some(&token), Method::GET, &ghost, None).await;
        assert_eq!(
            (s1, &b1["error"]["code"], &b1["error"]["message"]),
            (s2, &b2["error"]["code"], &b2["error"]["message"]),
            "{hidden} = {s1} {b1} but {ghost} = {s2} {b2}"
        );
    }
    // Progress and playback use the item id in their message.
    let (s1, b1, _) = env
        .call_with(
            Some(&token),
            Method::POST,
            &format!("/api/v1/items/{}/playback", f.movie),
            Some(playback_body()),
        )
        .await;
    let (s2, b2, _) = env
        .call_with(
            Some(&token),
            Method::POST,
            "/api/v1/items/ghost/playback",
            Some(playback_body()),
        )
        .await;
    assert_eq!(
        (s1, &b1["error"]["message"]),
        (s2, &b2["error"]["message"]),
        "playback: {s1} {b1} vs {s2} {b2}"
    );
}

/// `TestGrantsMakeLibrariesVisibleAndPlayable`.
#[tokio::test]
async fn grants_make_libraries_visible_and_playable() {
    let mut env = new_env().await;
    let f = fixture(&env).await;
    let token = env.sign_in("viewer", false).await;
    let viewer = env.user_id("viewer").await;
    let role = env.new_role("fans").await;
    env.call(
        Method::PUT,
        &format!("/api/v1/admin/users/{viewer}/roles"),
        Some(json!({"role_ids": [role]})),
    )
    .await;

    async fn visible(env: &Env, token: &str) -> Vec<String> {
        let (_, list, _) = env
            .call_with(Some(token), Method::GET, "/api/v1/libraries", None)
            .await;
        list["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["id"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    // A role grant shows the library and everything in it.
    grant(&env, &f.movie_lib, vec![role.clone()], vec![]).await;
    assert_eq!(
        visible(&env, &token).await,
        vec![f.movie_lib.clone()],
        "a role grant did not show the library"
    );
    for path in [
        format!("/api/v1/libraries/{}", f.movie_lib),
        format!("/api/v1/libraries/{}/titles", f.movie_lib),
        format!("/api/v1/movies/{}", f.movie),
        format!("/images/movies/{}/poster", f.movie),
    ] {
        let (status, body, _) = env.call_with(Some(&token), Method::GET, &path, None).await;
        assert_eq!(status, 200, "GET {path} = {body}");
    }
    // The fixture file has no probed tracks, so playback answers 409; what
    // matters is that it is no longer 404.
    let (status, body, _) = env
        .call_with(
            Some(&token),
            Method::POST,
            &format!("/api/v1/items/{}/playback", f.movie),
            Some(playback_body()),
        )
        .await;
    assert_ne!(status, 404, "playback = {status} {body}");
    let (status, _, _) = env
        .call_with(
            Some(&token),
            Method::PUT,
            &format!("/api/v1/items/{}/progress", f.movie),
            Some(json!({"position_ms": 1000, "duration_ms": 10000})),
        )
        .await;
    assert_eq!(status, 200);
    // The other library is still hidden.
    let (status, _, _) = env
        .call_with(
            Some(&token),
            Method::GET,
            &format!("/api/v1/series/{}", f.series),
            None,
        )
        .await;
    assert_eq!(status, 404, "the un-granted series");

    // A direct grant adds the shows library; the union is both.
    grant(&env, &f.show_lib, vec![], vec![viewer]).await;
    let mut both = visible(&env, &token).await;
    both.sort();
    let mut want = vec![f.movie_lib.clone(), f.show_lib.clone()];
    want.sort();
    assert_eq!(both, want, "the union of the grants");
    let (status, _, _) = env
        .call_with(
            Some(&token),
            Method::GET,
            &format!("/api/v1/episodes/{}", f.episode),
            None,
        )
        .await;
    assert_eq!(status, 200);

    // Removing the grants hides them again.
    grant(&env, &f.movie_lib, vec![], vec![]).await;
    grant(&env, &f.show_lib, vec![], vec![]).await;
    assert!(visible(&env, &token).await.is_empty());
    let (status, _, _) = env
        .call_with(
            Some(&token),
            Method::GET,
            &format!("/api/v1/movies/{}", f.movie),
            None,
        )
        .await;
    assert_eq!(status, 404, "the movie after removal");
}

/// `TestContinueWatchingOmitsLostLibraries`.
#[tokio::test]
async fn continue_watching_omits_lost_libraries() {
    let mut env = new_env().await;
    let f = fixture(&env).await;
    let token = env.sign_in("viewer", false).await;
    let viewer = env.user_id("viewer").await;
    grant(&env, &f.movie_lib, vec![], vec![viewer.clone()]).await;
    grant(&env, &f.show_lib, vec![], vec![viewer.clone()]).await;
    for id in [&f.movie, &f.episode] {
        let (status, _, _) = env
            .call_with(
                Some(&token),
                Method::PUT,
                &format!("/api/v1/items/{id}/progress"),
                Some(json!({"position_ms": 1000, "duration_ms": 10000})),
            )
            .await;
        assert_eq!(status, 200, "progress {id}");
    }
    async fn count(env: &Env, token: &str) -> usize {
        let (_, list, _) = env
            .call_with(Some(token), Method::GET, "/api/v1/continue-watching", None)
            .await;
        list["items"].as_array().map(Vec::len).unwrap_or(0)
    }
    assert_eq!(count(&env, &token).await, 2, "continue");
    grant(&env, &f.show_lib, vec![], vec![]).await;
    assert_eq!(count(&env, &token).await, 1, "continue after losing shows");
    grant(&env, &f.movie_lib, vec![], vec![]).await;
    assert_eq!(count(&env, &token).await, 0, "after losing all");
    // The progress rows are untouched: access returns them.
    grant(&env, &f.movie_lib, vec![], vec![viewer]).await;
    assert_eq!(count(&env, &token).await, 1, "after regrant");
}

/// `TestAdminSeesEverythingAndAdminOnlyRoutesStayAdminOnly`.
#[tokio::test]
async fn admin_sees_everything_and_admin_only_routes_stay_admin_only() {
    let mut env = new_env().await;
    let f = fixture(&env).await;
    for path in [
        format!("/api/v1/libraries/{}", f.movie_lib),
        format!("/api/v1/movies/{}", f.movie),
        format!("/api/v1/episodes/{}", f.episode),
    ] {
        let (status, body, _) = env.call(Method::GET, &path, None).await;
        assert_eq!(status, 200, "admin GET {path} = {body}");
    }
    // Activity and streams are administrator-only, never library-scoped.
    let viewer = env.sign_in("viewer", false).await;
    for (method, path) in [
        (Method::GET, "/api/v1/activity"),
        (Method::GET, "/api/v1/admin/streams"),
        (Method::GET, "/api/v1/admin/images/usage"),
        (
            Method::PATCH,
            &format!("/api/v1/libraries/{}", f.movie_lib)[..],
        ),
        (
            Method::DELETE,
            &format!("/api/v1/libraries/{}", f.movie_lib)[..],
        ),
    ] {
        let (status, _, _) = env
            .call_with(Some(&viewer), method.clone(), path, Some(json!({})))
            .await;
        assert_eq!(status, 403, "{method} {path} as a non-admin");
    }
}

/// `strs` is re-exported for a caller that needs it.
#[allow(dead_code)]
fn keep(body: &Value, key: &str) -> Vec<String> {
    strs(body, key)
}

/// `TestTitleListsExposeMetadataIDWithinLibraryAccess`.
#[tokio::test]
async fn title_lists_expose_metadata_id_within_library_access() {
    use http::Method;
    use moss_catalog::{TitleMetadata, OWNER_SERIES};

    for kind in [moss_catalog::TITLE_MOVIE, moss_catalog::TITLE_SERIES] {
        let mut env = new_env().await;
        let f = fixture(&env).await;
        let (library, item, owner) = if kind == moss_catalog::TITLE_SERIES {
            (f.show_lib.clone(), f.series.clone(), OWNER_SERIES)
        } else {
            (
                f.movie_lib.clone(),
                f.movie.clone(),
                moss_catalog::OWNER_MOVIE,
            )
        };
        let path = format!("/api/v1/libraries/{library}/titles");
        let viewer = env.sign_in("viewer", false).await;

        async fn assert_item(env: &Env, token: &str, path: &str, item: &str, want: Option<&str>) {
            let (status, body, _) = env.call_with(Some(token), Method::GET, path, None).await;
            assert_eq!(status, 200, "list = {body}");
            let rows = body["items"].as_array().cloned().unwrap_or_default();
            assert_eq!(rows.len(), 1, "list items = {rows:?}, want only {item}");
            assert_eq!(rows[0]["id"], serde_json::json!(item));
            match want {
                None => assert!(
                    rows[0].get("metadata_id").is_none_or(|v| v.is_null()),
                    "metadata_id = {:?}, want absent",
                    rows[0].get("metadata_id")
                ),
                Some(want) => assert_eq!(
                    rows[0]["metadata_id"],
                    serde_json::json!(want),
                    "metadata_id"
                ),
            }
        }
        async fn assert_denied(env: &Env, viewer: &str, path: &str) {
            let (status, body, _) = env.call_with(Some(viewer), Method::GET, path, None).await;
            assert_eq!(status, 404, "ungranted list = {status} {body}");
            assert_eq!(body["error"]["code"].as_str(), Some("not_found"));
            let (status, body, _) = env
                .call_with(Some(viewer), Method::GET, "/api/v1/titles", None)
                .await;
            assert_eq!(status, 200, "the global list = {body}");
            assert!(
                body["items"].as_array().map(Vec::len) == Some(0),
                "ungranted global list = {body}"
            );
        }

        assert_item(&env, &env.token.clone(), &path, &item, None).await;
        assert_denied(&env, &viewer, &path).await;
        env.call(
            Method::PUT,
            &format!("/api/v1/admin/libraries/{library}/access"),
            Some(json!({"role_ids": [], "user_ids": [env.user_id("viewer").await]})),
        )
        .await;
        assert_item(&env, &viewer, &path, &item, None).await;

        let mut metadata = TitleMetadata {
            kind: kind.to_string(),
            provider: "tmdb".to_string(),
            provider_id: "42".to_string(),
            title: "Provider title".to_string(),
            detailed: true,
            ..TitleMetadata::default()
        };
        env.app
            .store
            .upsert_title_metadata(&mut metadata)
            .await
            .expect("title metadata");
        env.app
            .store
            .link_metadata(owner, &item, &metadata.id, &[])
            .await
            .expect("link");
        let token = env.token.clone();
        assert_item(&env, &token, &path, &item, Some(&metadata.id)).await;
        assert_item(&env, &viewer, &path, &item, Some(&metadata.id)).await;

        env.call(
            Method::PUT,
            &format!("/api/v1/admin/libraries/{library}/access"),
            Some(json!({"role_ids": [], "user_ids": []})),
        )
        .await;
        assert_denied(&env, &viewer, &path).await;
        assert_item(&env, &token, &path, &item, Some(&metadata.id)).await;
        let _ = &mut env;
    }
}

#[tokio::test]
async fn image_usage_counts_known_bytes() {
    let env = new_env().await;
    let f = fixture(&env).await;
    env.app
        .store
        .replace_images(
            moss_catalog::OWNER_EPISODE,
            &f.episode,
            moss_catalog::IMAGE_STILL,
            &[moss_catalog::Image {
                file_path: "still.jpg".into(),
                size_bytes: Some(123),
                ..Default::default()
            }],
        )
        .await
        .unwrap();
    let (status, body, _) = env
        .call(Method::GET, "/api/v1/admin/images/usage", None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(body["total_bytes"], 123);
    assert_eq!(
        body["kinds"],
        json!([{"kind":"poster","files":1,"bytes":0},{"kind":"still","files":1,"bytes":123},{"kind":"thumb","files":1,"bytes":0}])
    );
}
