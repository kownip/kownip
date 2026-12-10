//! Room passes in `/playback`: a Lounge Room member without library access
//! plays the room's current item, and nothing else.

use http::Method;
use serde_json::{json, Value};

use moss_platform::timestamp::Timestamp;
use moss_playback::lounge::actor::{ConnectRequest, Connection, ServerEvent};
use moss_playback::lounge::room::{Caps, Command};

use super::app_tests::{new_env, Env};

struct Fx {
    lib: String,
    movie: String,
    other: String,
    room: String,
    /// Holds the host's connection so the room stays open.
    _host: Connection,
    _guest: Connection,
}

pub(super) async fn movie(env: &Env, lib: &str, title: &str) -> String {
    let store = &env.app.store;
    let mut movie = moss_catalog::Movie {
        library_id: lib.to_string(),
        title: title.to_string(),
        sort_title: title.to_lowercase(),
        ..moss_catalog::Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    let mut file = moss_catalog::VideoFile {
        owner_kind: moss_catalog::OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: lib.to_string(),
        rel_path: format!("{title}.mkv"),
        size: 1,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        duration_ms: 600_000,
        media_info: "{}".to_string(),
        probed_at: Timestamp(2_000),
        ..moss_catalog::VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    movie.id
}

pub(super) fn connect(member: &str, user: &str) -> ConnectRequest {
    ConnectRequest {
        member_id: member.to_string(),
        user_id: user.to_string(),
        name: member.to_string(),
        caps: Caps { rate: true },
        has_code: false,
    }
}

/// The next event of `conn` that `pick` accepts, or a failure after 5 s.
async fn expect<T>(conn: &mut Connection, pick: impl Fn(&ServerEvent) -> Option<T>) -> T {
    loop {
        let event = tokio::time::timeout(std::time::Duration::from_secs(5), conn.events.recv())
            .await
            .expect("timed out waiting for an event")
            .expect("connection closed");
        if let Some(value) = pick(&event) {
            return value;
        }
    }
}

/// A room of the admin "host" playing `movie`; "guest" holds a pass and is a
/// member; "invitee" holds a pass but never joins.
async fn fixture(env: &mut Env) -> (Fx, String, String, String) {
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let movie_id = movie(env, &lib, "Heat").await;
    let other = movie(env, &lib, "Ronin").await;
    let host = env.user_id("admin").await;
    let guest_token = env.sign_in("guest", false).await;
    let guest = env.user_id("guest").await;
    let invitee_token = env.sign_in("invitee", false).await;
    let invitee = env.user_id("invitee").await;
    let handle = env
        .app
        .lounges
        .create(
            host.clone(),
            "admin".into(),
            Some(movie_id.clone()),
            None,
            None,
        )
        .await
        .expect("room");
    let host_conn = handle.connect(connect("h", &host)).await.expect("host");
    host_conn
        .send(Command::Share {
            user_ids: vec![guest.clone(), invitee.clone()],
        })
        .await;
    let guest_conn = handle.connect(connect("g", &guest)).await.expect("guest");
    (
        Fx {
            lib,
            movie: movie_id,
            other,
            room: handle.id().to_string(),
            _host: host_conn,
            _guest: guest_conn,
        },
        guest_token,
        invitee_token,
        guest,
    )
}

fn body(room: &str) -> Value {
    json!({
        "profile": {"protocols": ["hls"], "packagers": ["fmp4", "mpegts"]},
        "lounge": room,
    })
}

async fn play(env: &Env, token: &str, item: &str, room: &str) -> u16 {
    let (status, _, _) = env
        .call_with(
            Some(token),
            Method::POST,
            &format!("/api/v1/items/{item}/playback"),
            Some(body(room)),
        )
        .await;
    status
}

#[tokio::test]
async fn a_pass_only_member_plays_the_rooms_item() {
    let mut env = new_env().await;
    let (fx, guest, invitee, _) = fixture(&mut env).await;

    // The room's item: the pass opens it (the fixture file has no probed
    // tracks, so it is not a 200; what matters is that it is not a 404).
    let status = play(&env, &guest, &fx.movie, &fx.room).await;
    assert_ne!(status, 404, "a member with a pass");
    // Without the room, a different item, an unknown room, or a pass holder
    // who never joined: nothing.
    let (status, _, _) = env
        .call_with(
            Some(&guest),
            Method::POST,
            &format!("/api/v1/items/{}/playback", fx.movie),
            Some(json!({"profile": {"protocols": ["hls"], "packagers": ["fmp4"]}})),
        )
        .await;
    assert_eq!(status, 404, "no lounge named");
    assert_eq!(
        play(&env, &guest, &fx.other, &fx.room).await,
        404,
        "wrong item"
    );
    assert_eq!(play(&env, &guest, &fx.movie, "nope").await, 404, "no room");
    assert_eq!(
        play(&env, &invitee, &fx.movie, &fx.room).await,
        404,
        "a pass holder who is not a member"
    );

    // The pass does not reach watch state.
    let (status, _, _) = env
        .call_with(
            Some(&guest),
            Method::PUT,
            &format!("/api/v1/items/{}/progress", fx.movie),
            Some(json!({"position_ms": 1000, "duration_ms": 10000})),
        )
        .await;
    assert_eq!(status, 404, "progress needs own access");

    // Turning sharing off closes the pass.
    env.app
        .store
        .update_library(
            &fx.lib,
            &moss_catalog::LibraryPatch {
                lounge_sharing: Some(false),
                ..moss_catalog::LibraryPatch::default()
            },
        )
        .await
        .expect("patch");
    assert_eq!(
        play(&env, &guest, &fx.movie, &fx.room).await,
        404,
        "sharing off"
    );
}

#[tokio::test]
async fn a_user_without_a_pass_gets_no_room_access() {
    let mut env = new_env().await;
    let (fx, _, _, _) = fixture(&mut env).await;
    let stranger = env.sign_in("stranger", false).await;
    assert_eq!(play(&env, &stranger, &fx.movie, &fx.room).await, 404);
}

#[tokio::test]
async fn own_access_ignores_the_room() {
    let mut env = new_env().await;
    let (fx, _, _, _) = fixture(&mut env).await;
    let viewer = env.sign_in("viewer", false).await;
    let viewer_id = env.user_id("viewer").await;
    let (status, body, _) = env
        .call(
            Method::PUT,
            &format!("/api/v1/admin/libraries/{}/access", fx.lib),
            Some(json!({"role_ids": [], "user_ids": [viewer_id]})),
        )
        .await;
    assert_eq!(status, 200, "grant: {body}");
    // Not in the room and the room id is bogus; own access decides.
    assert_ne!(play(&env, &viewer, &fx.movie, "nope").await, 404);
    assert_ne!(play(&env, &viewer, &fx.other, "").await, 404);
}

#[tokio::test]
async fn revoking_a_members_grant_removes_them_from_the_room() {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let movie_id = movie(&env, &lib, "Heat").await;
    let host = env.user_id("admin").await;
    env.sign_in("viewer", false).await;
    let viewer = env.user_id("viewer").await;
    env.app
        .access
        .set_library_access(&lib, &[], std::slice::from_ref(&viewer))
        .await
        .expect("grant");
    let handle = env
        .app
        .lounges
        .create(host.clone(), "admin".into(), Some(movie_id), None, None)
        .await
        .expect("room");
    let _host_conn = handle.connect(connect("h", &host)).await.expect("host");
    let mut req = connect("v", &viewer);
    req.has_code = true;
    let mut conn = handle.connect(req).await.expect("viewer joins with access");

    env.app
        .access
        .set_library_access(&lib, &[], &[])
        .await
        .expect("revoke");
    env.app.lounges.recheck_all().await;
    expect(&mut conn, |e| {
        matches!(e, ServerEvent::Removed(_)).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_removed_file_ends_the_room() {
    let env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let movie_id = movie(&env, &lib, "Heat").await;
    let host = env.user_id("admin").await;
    let handle = env
        .app
        .lounges
        .create(
            host.clone(),
            "admin".into(),
            Some(movie_id.clone()),
            None,
            None,
        )
        .await
        .expect("room");
    let mut conn = handle.connect(connect("h", &host)).await.expect("host");
    let file = env
        .app
        .store
        .list_movie_files(&movie_id)
        .await
        .expect("files")
        .remove(0);
    env.app
        .store
        .mark_file_removed(&file.id, Timestamp(5_000))
        .await
        .expect("remove");
    env.app
        .lounges
        .file_gone(std::slice::from_ref(&file.id))
        .await;
    expect(&mut conn, |e| {
        matches!(e, ServerEvent::Ended(_)).then_some(())
    })
    .await;
    // The actor deletes the room and leaves the registry just after it ends.
    for _ in 0..100 {
        if env.app.lounges.by_id(handle.id()).is_none() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the ended room is still registered");
}
