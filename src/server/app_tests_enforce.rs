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

/// `strs` is re-exported for a caller that needs it.
#[allow(dead_code)]
fn keep(body: &Value, key: &str) -> Vec<String> {
    strs(body, key)
}
