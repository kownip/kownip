//! The event stream over a real listener and a real WebSocket client: who
//! hears what, `reset`, and the stream ending with its session. What each
//! store announces is tested with the store.

use std::net::SocketAddr;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use http::HeaderValue;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::app_tests::{new_env, Env};
use moss_platform::changes::Change;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn serve(env: &Env) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let router = env
        .router()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    addr
}

async fn dial_with(addr: SocketAddr, token: Option<&str>) -> Result<Ws, WsError> {
    let mut request = format!("ws://{addr}/api/v1/events")
        .into_client_request()
        .expect("request");
    if let Some(token) = token {
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).expect("header"),
        );
    }
    tokio_tungstenite::connect_async(request)
        .await
        .map(|(ws, _)| ws)
}

/// Opens the stream and reads its first frame, which is always `reset`.
async fn open(addr: SocketAddr, token: &str) -> Ws {
    let mut ws = dial_with(addr, Some(token)).await.expect("dial");
    assert_eq!(
        recv(&mut ws).await,
        json!({"t": "reset", "reason": "connected"})
    );
    ws
}

/// The next text frame as JSON; `Null` for a close or the end.
async fn recv(ws: &mut Ws) -> Value {
    loop {
        let next = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out waiting for a frame");
        match next {
            Some(Ok(Message::Text(text))) => return serde_json::from_str(text.as_str()).unwrap(),
            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return Value::Null,
            Some(Ok(_)) => {}
        }
    }
}

/// Reads until the close; its code.
async fn closed_with(ws: &mut Ws) -> Option<CloseCode> {
    loop {
        let next = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out waiting for the close");
        match next {
            Some(Ok(Message::Close(frame))) => return frame.map(|f| f.code),
            None | Some(Err(_)) => return None,
            Some(Ok(_)) => {}
        }
    }
}

async fn assert_unauthenticated(ws: &mut Ws) {
    assert_eq!(
        recv(ws).await,
        json!({"t": "error", "code": "unauthenticated"})
    );
    assert_eq!(closed_with(ws).await, Some(CloseCode::Policy));
}

/// A frame that marks the end of what came before: a change only `who`
/// may hear, published after everything the test sent.
async fn marker(env: &Env, ws: &mut Ws, user_id: &str) {
    env.app
        .db
        .announce(vec![Change::request("marker", user_id)]);
    assert_eq!(
        recv(ws).await,
        json!({"t": "change", "kind": "request", "ids": ["marker"]})
    );
}

struct Fx {
    env: Env,
    addr: SocketAddr,
    alice: String,
    alice_id: String,
    bob: String,
    bob_id: String,
}

async fn fixture() -> Fx {
    let mut env = new_env().await;
    let alice = env.sign_in("alice", false).await;
    let bob = env.sign_in("bob", false).await;
    let addr = serve(&env).await;
    Fx {
        alice_id: env.user_id("alice").await,
        bob_id: env.user_id("bob").await,
        env,
        addr,
        alice,
        bob,
    }
}

#[tokio::test]
async fn an_admin_hears_every_kind_and_a_user_only_their_own_requests() {
    let fx = fixture().await;
    let mut admin = open(fx.addr, &fx.env.token).await;
    let mut alice = open(fx.addr, &fx.alice).await;
    let mut bob = open(fx.addr, &fx.bob).await;
    fx.env.app.db.announce(vec![
        Change::job("j1"),
        Change::grab("g1"),
        Change::request("r-alice", fx.alice_id.clone()),
        Change::request("r-bob", fx.bob_id.clone()),
    ]);
    assert_eq!(
        recv(&mut admin).await,
        json!({"t": "change", "kind": "job", "ids": ["j1"]})
    );
    assert_eq!(
        recv(&mut admin).await,
        json!({"t": "change", "kind": "grab", "ids": ["g1"]})
    );
    assert_eq!(
        recv(&mut admin).await,
        json!({"t": "change", "kind": "request", "ids": ["r-alice", "r-bob"]})
    );
    assert_eq!(
        recv(&mut alice).await,
        json!({"t": "change", "kind": "request", "ids": ["r-alice"]})
    );
    assert_eq!(
        recv(&mut bob).await,
        json!({"t": "change", "kind": "request", "ids": ["r-bob"]})
    );
}

#[tokio::test]
async fn a_user_never_hears_admin_only_kinds_or_another_users_requests() {
    let fx = fixture().await;
    let mut alice = open(fx.addr, &fx.alice).await;
    for n in 0..10 {
        fx.env.app.db.announce(vec![Change::job(format!("j{n}"))]);
        fx.env.app.db.announce(vec![Change::grab(format!("g{n}"))]);
        fx.env
            .app
            .db
            .announce(vec![Change::request(format!("r{n}"), fx.bob_id.clone())]);
    }
    // The first frame alice gets is the marker: nothing before it reached her.
    marker(&fx.env, &mut alice, &fx.alice_id).await;
}

#[tokio::test]
async fn a_reconnect_starts_with_reset() {
    let fx = fixture().await;
    let mut admin = open(fx.addr, &fx.env.token).await;
    admin.close(None).await.expect("close");
    // Changes while it was away are not replayed; the reset covers them.
    fx.env.app.db.announce(vec![Change::job("missed")]);
    let mut again = open(fx.addr, &fx.env.token).await;
    marker(&fx.env, &mut again, "anyone").await;
}

#[tokio::test]
async fn signing_out_closes_the_stream_of_that_session_only() {
    let fx = fixture().await;
    let users = &fx.env.app.users;
    let other = users
        .create_session(&fx.alice_id, moss_platform::timestamp::HOUR)
        .await
        .expect("second session");
    let mut phone = open(fx.addr, &fx.alice).await;
    let mut tablet = open(fx.addr, &other.token).await;
    let (status, body, _) = fx
        .env
        .call_with(
            Some(&fx.alice),
            http::Method::POST,
            "/api/v1/auth/logout",
            None,
        )
        .await;
    assert_eq!(status, 204, "{body}");
    assert_unauthenticated(&mut phone).await;
    marker(&fx.env, &mut tablet, &fx.alice_id).await;
}

#[tokio::test]
async fn revoking_the_session_closes_the_stream() {
    let fx = fixture().await;
    let users = &fx.env.app.users;
    let (session, _) = users.lookup_session(&fx.alice).await.expect("session");
    let mut alice = open(fx.addr, &fx.alice).await;
    users.revoke_session(&session.id).await.expect("revoke");
    assert_unauthenticated(&mut alice).await;
}

#[tokio::test]
async fn disabling_the_user_closes_their_streams() {
    let fx = fixture().await;
    let mut alice = open(fx.addr, &fx.alice).await;
    let mut bob = open(fx.addr, &fx.bob).await;
    let (status, body, _) = fx
        .env
        .call(
            http::Method::PATCH,
            &format!("/api/v1/admin/users/{}", fx.alice_id),
            Some(json!({"disabled": true})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_unauthenticated(&mut alice).await;
    marker(&fx.env, &mut bob, &fx.bob_id).await;
}

#[tokio::test]
async fn demoting_an_admin_closes_their_stream() {
    let mut fx = fixture().await;
    let carol = fx.env.sign_in("carol", true).await;
    let carol_id = fx.env.user_id("carol").await;
    let mut ws = open(fx.addr, &carol).await;
    let (status, body, _) = fx
        .env
        .call(
            http::Method::PATCH,
            &format!("/api/v1/admin/users/{carol_id}"),
            Some(json!({"is_admin": false})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_unauthenticated(&mut ws).await;
}

#[tokio::test]
async fn the_stream_needs_a_session_and_the_servers_own_origin() {
    let fx = fixture().await;
    match dial_with(fx.addr, None).await {
        Err(WsError::Http(response)) => assert_eq!(response.status(), 401),
        other => panic!("not refused: {other:?}"),
    }
    let mut request = format!("ws://{}/api/v1/events", fx.addr)
        .into_client_request()
        .expect("request");
    let headers = request.headers_mut();
    let bearer = format!("Bearer {}", fx.alice);
    headers.insert("authorization", HeaderValue::from_str(&bearer).unwrap());
    headers.insert(
        "origin",
        HeaderValue::from_static("https://elsewhere.example"),
    );
    match tokio_tungstenite::connect_async(request).await {
        Err(WsError::Http(response)) => assert_eq!(response.status(), 403),
        other => panic!("not refused: {other:?}"),
    }
}

#[tokio::test]
async fn a_client_that_sends_data_is_closed() {
    let fx = fixture().await;
    let mut alice = open(fx.addr, &fx.alice).await;
    alice
        .send(Message::Text("{\"t\":\"ping\"}".into()))
        .await
        .expect("send");
    assert_eq!(closed_with(&mut alice).await, Some(CloseCode::Unsupported));
}

#[tokio::test]
async fn a_saved_preference_reaches_that_users_devices_and_nobody_else() {
    let fx = fixture().await;
    let mut admin = open(fx.addr, &fx.env.token).await;
    let mut phone = open(fx.addr, &fx.alice).await;
    let mut bob = open(fx.addr, &fx.bob).await;
    // A second device of alice, with its own session.
    let other = fx
        .env
        .app
        .users
        .create_session(&fx.alice_id, moss_platform::timestamp::HOUR)
        .await
        .expect("second session");
    let mut tablet = open(fx.addr, &other.token).await;
    let (status, body, _) = fx
        .env
        .call_with(
            Some(&fx.alice),
            http::Method::PUT,
            "/api/v1/me/preferences/appearance",
            Some(json!({"value": {"version": 1, "scheme": "ocean"}})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let heard = json!({"t": "change", "kind": "preference", "ids": ["appearance"]});
    assert_eq!(recv(&mut phone).await, heard);
    assert_eq!(recv(&mut tablet).await, heard);
    // A refused document announces nothing; the clear is announced.
    let (status, _, _) = fx
        .env
        .call_with(
            Some(&fx.alice),
            http::Method::PUT,
            "/api/v1/me/preferences/appearance",
            Some(json!({"value": {"version": 1, "scheme": "amber"}})),
        )
        .await;
    assert_eq!(status, 400);
    let (status, _, _) = fx
        .env
        .call_with(
            Some(&fx.alice),
            http::Method::DELETE,
            "/api/v1/me/preferences/appearance",
            None,
        )
        .await;
    assert_eq!(status, 204);
    assert_eq!(recv(&mut phone).await, heard);
    // Neither another user nor an administrator heard any of it: their
    // first frame is the marker that was published after everything.
    marker(&fx.env, &mut bob, &fx.bob_id).await;
    marker(&fx.env, &mut admin, "anyone").await;
}

/// A poster stored in a library reaches the stream of everyone who may see
/// it, and follows a change of who that is.
#[tokio::test]
async fn stored_artwork_reaches_everyone_who_may_see_the_library() {
    let fx = fixture().await;
    let library = fx.env.create_library("Films", "movies").await;
    let store = &fx.env.app.store;
    let films = store.get_library(&library).await.expect("library");
    let film = moss_catalog::testing::movie(store, &films, "Alpha", 2000).await;
    moss_catalog::testing::file(store, &films, &film, "Alpha.mkv").await;
    let access = format!("/api/v1/admin/libraries/{library}/access");
    let grant = |users: Vec<String>| {
        let body = json!({"role_ids": [], "user_ids": users});
        fx.env.call(http::Method::PUT, &access, Some(body))
    };
    let poster = || async {
        let image = moss_catalog::Image {
            file_path: "images/a.jpg".to_string(),
            ..moss_catalog::Image::default()
        };
        store
            .replace_images(
                moss_catalog::OWNER_MOVIE,
                &film.id,
                moss_catalog::IMAGE_POSTER,
                &[image],
            )
            .await
            .expect("poster");
    };
    let heard = json!({"t": "change", "kind": "library", "ids": [library]});

    let mut admin = open(fx.addr, &fx.env.token).await;
    let mut alice = open(fx.addr, &fx.alice).await;
    let mut bob = open(fx.addr, &fx.bob).await;
    // The grant itself tells alice: titles came into her view.
    assert_eq!(grant(vec![fx.alice_id.clone()]).await.0, 200);
    assert_eq!(recv(&mut admin).await, heard);
    assert_eq!(recv(&mut alice).await, heard);
    poster().await;
    assert_eq!(recv(&mut admin).await, heard);
    assert_eq!(recv(&mut alice).await, heard);

    // The grant moves from alice to bob.
    assert_eq!(grant(vec![fx.bob_id.clone()]).await.0, 200);
    assert_eq!(recv(&mut bob).await, heard, "bob's first frame");
    poster().await;
    assert_eq!(recv(&mut bob).await, heard);
    marker(&fx.env, &mut alice, &fx.alice_id).await;
}
