//! The Lounge Room socket over a real listener and a real WebSocket client.

use std::net::SocketAddr;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use http::HeaderValue;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use moss_platform::http::origin::origin_allowed;

use super::app_tests::{new_env, Env};
use super::app_tests_lounge::movie;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
/// What a socket runs over.
pub(super) trait Io: AsyncRead + AsyncWrite + Unpin {}
impl<S: AsyncRead + AsyncWrite + Unpin> Io for S {}

type DialError = tokio_tungstenite::tungstenite::Error;

/// Serves the env's router on a free local port.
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

async fn dial_with(
    addr: SocketAddr,
    room: &str,
    token: &str,
    origin: Option<&str>,
    code: Option<&str>,
) -> Result<Ws, DialError> {
    let query = code.map(|c| format!("?code={c}")).unwrap_or_default();
    let mut request = format!("ws://{addr}/api/v1/lounges/{room}/ws{query}")
        .into_client_request()
        .expect("request");
    request.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}")).expect("header"),
    );
    if let Some(origin) = origin {
        request
            .headers_mut()
            .insert("origin", HeaderValue::from_str(origin).expect("header"));
    }
    tokio_tungstenite::connect_async(request)
        .await
        .map(|(ws, _)| ws)
}

async fn dial(addr: SocketAddr, room: &str, token: &str) -> Ws {
    dial_with(addr, room, token, None, None)
        .await
        .expect("dial")
}

pub(super) async fn send<S: Io>(ws: &mut WebSocketStream<S>, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .expect("send");
}

/// The next frame: JSON for a text frame, `Null` for a close or the end.
pub(super) async fn recv<S: Io>(ws: &mut WebSocketStream<S>) -> Value {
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

/// The next frame of type `t`, skipping others.
async fn recv_t(ws: &mut Ws, t: &str) -> Value {
    for _ in 0..50 {
        let frame = recv(ws).await;
        if frame["t"] == t {
            return frame;
        }
        assert_ne!(frame, Value::Null, "closed while waiting for {t}");
    }
    panic!("no {t} frame");
}

/// Reads until the socket closes; returns the close code, if one came.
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

pub(super) async fn hello<S: Io>(ws: &mut WebSocketStream<S>, device: &str) {
    send(
        ws,
        json!({"t":"hello","device_id":device,"caps":{"rate":true},"engine":"test"}),
    )
    .await;
}

struct Fx {
    _env: Env,
    addr: SocketAddr,
    host_token: String,
    room: String,
    code: String,
    host_id: String,
    guest_token: String,
    guest_id: String,
    /// A user without library access.
    outsider_token: String,
    outsider_id: String,
}

/// A room of the admin over "Heat"; "guest" has library access, "outsider"
/// has none.
async fn fixture() -> Fx {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let heat = movie(&env, &lib, "Heat").await;
    let guest_token = env.sign_in("guest", false).await;
    let guest_id = env.user_id("guest").await;
    let outsider_token = env.sign_in("outsider", false).await;
    let outsider_id = env.user_id("outsider").await;
    env.app
        .access
        .set_library_access(&lib, &[], std::slice::from_ref(&guest_id))
        .await
        .expect("grant");
    let (status, made, _) = env
        .call(
            http::Method::POST,
            "/api/v1/lounges",
            Some(json!({"item_id": heat})),
        )
        .await;
    assert_eq!(status, 201, "{made}");
    let addr = serve(&env).await;
    Fx {
        host_id: env.user_id("admin").await,
        host_token: env.token.clone(),
        room: made["id"].as_str().unwrap().to_string(),
        code: made["code"].as_str().unwrap().to_string(),
        addr,
        _env: env,
        guest_token,
        guest_id,
        outsider_token,
        outsider_id,
    }
}

impl Fx {
    async fn host(&self) -> (Ws, Value) {
        let mut ws = dial(self.addr, &self.room, &self.host_token).await;
        hello(&mut ws, "host-dev").await;
        let welcome = recv(&mut ws).await;
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        (ws, welcome)
    }

    async fn close_room_to_code_holders(&self, host: &mut Ws) {
        send(host, json!({"t":"set_settings","access":"closed"})).await;
        for _ in 0..20 {
            let frame = recv(host).await;
            if frame["t"] == "state" && frame["room"]["settings"]["access"] == "closed" {
                return;
            }
        }
        panic!("the room did not close");
    }
}

#[tokio::test]
async fn two_clients_join_and_a_play_reaches_both() {
    let fx = fixture().await;
    let (mut host, welcome) = fx.host().await;
    assert_eq!(welcome["member_id"], format!("{}:host-dev", fx.host_id));
    assert_eq!(welcome["room"]["phase"], "paused");
    assert_eq!(welcome["room"]["settings"]["gate_timeout_ms"], 5000);
    assert!(welcome["server_now"].as_i64().unwrap() > 1_600_000_000_000);

    let mut guest = dial(fx.addr, &fx.room, &fx.guest_token).await;
    hello(&mut guest, "phone").await;
    let guest_welcome = recv(&mut guest).await;
    assert_eq!(guest_welcome["t"], "welcome");
    loop {
        let members = recv_t(&mut host, "members").await;
        if members["members"].as_array().unwrap().len() == 2 {
            break;
        }
    }

    let rev = guest_welcome["room"]["rev"].as_u64().unwrap();
    send(&mut host, json!({"t":"play","seen_rev":rev})).await;
    for ws in [&mut host, &mut guest] {
        let state = recv_t(ws, "state").await;
        assert!(state["room"]["rev"].as_u64().unwrap() > rev, "{state}");
        assert_ne!(state["room"]["phase"], "paused", "{state}");
    }
}

#[tokio::test]
async fn ping_is_answered_with_both_server_times() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let before = moss_platform::timestamp::Timestamp::now().0;
    send(&mut host, json!({"t":"ping","c0":123.5})).await;
    let pong = recv_t(&mut host, "pong").await;
    let after = moss_platform::timestamp::Timestamp::now().0;
    assert_eq!(pong["c0"], 123.5);
    let (s1, s2) = (pong["s1"].as_i64().unwrap(), pong["s2"].as_i64().unwrap());
    assert!(before <= s1 && s1 <= s2 && s2 <= after, "{pong}");
}

#[tokio::test]
async fn bad_frames_get_an_error_and_keep_the_socket() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    host.send(Message::Text("not json".into())).await.unwrap();
    assert_eq!(recv_t(&mut host, "error").await["code"], "bad_message");
    send(&mut host, json!({"t":"nope"})).await;
    assert_eq!(recv_t(&mut host, "error").await["code"], "bad_message");
    send(&mut host, json!({"t":"hello","device_id":"x","caps":{}})).await;
    assert_eq!(recv_t(&mut host, "error").await["code"], "bad_message");
    send(&mut host, json!({"t":"ping","c0":1})).await;
    recv_t(&mut host, "pong").await;
}

#[tokio::test]
async fn the_origin_must_be_the_servers_own() {
    let fx = fixture().await;
    let own = format!("http://{}", fx.addr);
    for bad in [
        "http://evil.example",
        "http://127.0.0.1:1",
        "null",
        "https://127.0.0.1",
    ] {
        let err = dial_with(fx.addr, &fx.room, &fx.host_token, Some(bad), None)
            .await
            .err()
            .unwrap_or_else(|| panic!("{bad} was accepted"));
        match err {
            DialError::Http(response) => {
                assert_eq!(response.status(), 403, "{bad}");
                let body = String::from_utf8(response.body().clone().unwrap_or_default()).unwrap();
                assert!(body.contains("forbidden_origin"), "{body}");
            }
            other => panic!("{bad}: {other}"),
        }
    }
    // The server's own origin and a client without Origin (not a browser).
    let mut ws = dial_with(fx.addr, &fx.room, &fx.host_token, Some(&own), None)
        .await
        .expect("own origin");
    hello(&mut ws, "d").await;
    assert_eq!(recv(&mut ws).await["t"], "welcome");
    let mut ws = dial_with(fx.addr, &fx.room, &fx.guest_token, None, None)
        .await
        .expect("no origin");
    hello(&mut ws, "d").await;
    assert_eq!(recv(&mut ws).await["t"], "welcome");

    // An unknown room is a 404 and the sign-in gate still applies.
    match dial_with(fx.addr, "nope", &fx.host_token, None, None).await {
        Err(DialError::Http(response)) => assert_eq!(response.status(), 404),
        other => panic!("{other:?}"),
    }
    match dial_with(fx.addr, &fx.room, "bad-token", None, None).await {
        Err(DialError::Http(response)) => assert_eq!(response.status(), 401),
        other => panic!("{other:?}"),
    }
}

/// A request that asks for no upgrade gets the answer of the checks first.
#[tokio::test]
async fn the_room_is_checked_before_the_upgrade() {
    let fx = fixture().await;
    let get = async |room: &str| {
        let path = format!("/api/v1/lounges/{room}/ws");
        let (status, body, _) = fx._env.call(http::Method::GET, &path, None).await;
        (status, body)
    };
    let (status, body) = get("nope").await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["error"]["details"]["resource"], "lounge_room");
    let (status, body) = get(&fx.room).await;
    assert_eq!(status, 400, "{body}");
}

#[test]
fn origin_rule_compares_host_and_port() {
    let headers = |pairs: &[(&str, &str)]| {
        let mut map = http::HeaderMap::new();
        for (k, v) in pairs {
            map.insert(
                http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        map
    };
    for good in [
        &[("host", "moss.lan:8080")][..],
        &[
            ("host", "moss.lan:8080"),
            ("origin", "http://moss.lan:8080"),
        ],
        &[("host", "Moss.lan"), ("origin", "https://moss.lan")],
        &[("host", "moss.lan"), ("origin", "http://MOSS.lan")],
        &[("host", "moss.lan:443"), ("origin", "https://moss.lan")],
        &[("host", "moss.lan"), ("origin", "https://moss.lan:443")],
        &[("host", "moss.lan:80"), ("origin", "https://moss.lan")],
    ] {
        assert!(origin_allowed(&headers(good)), "{good:?}");
    }
    for bad in [
        &[("host", "moss.lan"), ("origin", "http://moss.lan:81")][..],
        &[("host", "moss.lan"), ("origin", "http://other.lan")],
        &[("host", "moss.lan:8080"), ("origin", "http://moss.lan")],
        &[("host", "moss.lan"), ("origin", "null")],
        &[("host", "moss.lan"), ("origin", "ftp://moss.lan")],
        &[("origin", "http://moss.lan")],
    ] {
        assert!(!origin_allowed(&headers(bad)), "{bad:?}");
    }
}

#[tokio::test]
async fn no_hello_in_ten_seconds_is_bad_hello() {
    let fx = fixture().await;
    let mut ws = dial(fx.addr, &fx.room, &fx.host_token).await;
    // Time stands still until every task waits; then it jumps to the
    // server's 10 s hello timer.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(11)).await;
    tokio::time::resume();
    let frame = recv(&mut ws).await;
    assert_eq!(frame, json!({"t":"error","code":"bad_hello"}));
    assert_eq!(recv(&mut ws).await, Value::Null, "then it closes");
}

#[tokio::test]
async fn a_wrong_first_frame_is_bad_hello() {
    let fx = fixture().await;
    let mut ws = dial(fx.addr, &fx.room, &fx.host_token).await;
    send(&mut ws, json!({"t":"play","seen_rev":0})).await;
    assert_eq!(recv(&mut ws).await["code"], "bad_hello");
    assert_eq!(recv(&mut ws).await, Value::Null);
}

#[tokio::test]
async fn an_oversized_frame_closes_with_1009() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let big = json!({"t":"ping","c0":"x".repeat(5000)}).to_string();
    host.send(Message::Text(big.into())).await.unwrap();
    assert_eq!(closed_with(&mut host).await, Some(CloseCode::Size));
}

#[tokio::test]
async fn a_binary_frame_closes_the_socket() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    host.send(Message::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    assert_eq!(closed_with(&mut host).await, Some(CloseCode::Unsupported));
}

#[tokio::test]
async fn a_flood_is_rate_limited_and_closed() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    for i in 0..80 {
        send(&mut host, json!({"t":"ping","c0":i})).await;
    }
    let mut pongs = 0;
    let mut limited = false;
    loop {
        let frame = recv(&mut host).await;
        match frame["t"].as_str() {
            Some("pong") => pongs += 1,
            Some("error") => {
                assert_eq!(frame["code"], "rate_limited");
                limited = true;
            }
            Some(_) => {}
            None => break,
        }
    }
    assert!(limited, "no rate_limited error");
    assert!((10..80).contains(&pongs), "{pongs} pongs");
}

#[tokio::test]
async fn a_closed_room_needs_its_code() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    fx.close_room_to_code_holders(&mut host).await;

    let mut guest = dial(fx.addr, &fx.room, &fx.guest_token).await;
    hello(&mut guest, "d").await;
    assert_eq!(
        recv(&mut guest).await,
        json!({"t":"error","code":"need_code"})
    );
    assert_eq!(recv(&mut guest).await, Value::Null);

    // The code, in any case and with a dash, opens it.
    let code = format!("{}-{}", &fx.code[..5], fx.code[5..].to_lowercase());
    let mut guest = dial_with(fx.addr, &fx.room, &fx.guest_token, None, Some(&code))
        .await
        .expect("dial");
    hello(&mut guest, "d").await;
    assert_eq!(recv(&mut guest).await["t"], "welcome");
}

#[tokio::test]
async fn wrong_codes_on_the_socket_count_toward_the_limit() {
    let fx = fixture().await;
    for i in 0..5 {
        let mut ws = dial_with(
            fx.addr,
            &fx.room,
            &fx.guest_token,
            None,
            Some(&format!("WRONG{i}")),
        )
        .await
        .expect("dial");
        hello(&mut ws, "d").await;
        recv(&mut ws).await;
    }
    match dial_with(fx.addr, &fx.room, &fx.guest_token, None, Some("WRONG9")).await {
        Err(DialError::Http(response)) => assert_eq!(response.status(), 429),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_user_without_access_waits_for_the_host() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;

    // Without the code: nothing to wait for.
    let mut ws = dial(fx.addr, &fx.room, &fx.outsider_token).await;
    hello(&mut ws, "tv").await;
    assert_eq!(recv(&mut ws).await["code"], "need_share");
    assert_eq!(recv(&mut ws).await, Value::Null);

    // With the code: pending, then the host decides.
    let mut ws = dial_with(fx.addr, &fx.room, &fx.outsider_token, None, Some(&fx.code))
        .await
        .expect("dial");
    hello(&mut ws, "tv").await;
    assert_eq!(
        recv(&mut ws).await,
        json!({"t":"pending","reason":"approval"})
    );
    let prompt = recv_t(&mut host, "share_prompt").await;
    assert_eq!(prompt["kind"], "join");
    assert_eq!(
        prompt["users"],
        json!([{"user_id": fx.outsider_id, "name": "outsider"}])
    );
    send(
        &mut host,
        json!({"t":"share_decision","user_id":fx.outsider_id,"allow":true}),
    )
    .await;
    let welcome = recv(&mut ws).await;
    assert_eq!(welcome["t"], "welcome", "{welcome}");
    assert_eq!(welcome["member_id"], format!("{}:tv", fx.outsider_id));
}

#[tokio::test]
async fn a_declined_request_is_need_share() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let mut ws = dial_with(fx.addr, &fx.room, &fx.outsider_token, None, Some(&fx.code))
        .await
        .expect("dial");
    hello(&mut ws, "tv").await;
    assert_eq!(recv(&mut ws).await["t"], "pending");
    recv_t(&mut host, "share_prompt").await;
    send(
        &mut host,
        json!({"t":"share_decision","user_id":fx.outsider_id,"allow":false}),
    )
    .await;
    assert_eq!(recv(&mut ws).await["code"], "need_share");
    assert_eq!(recv(&mut ws).await, Value::Null);
}

#[tokio::test]
async fn a_kick_sends_removed_and_closes() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let mut guest = dial(fx.addr, &fx.room, &fx.guest_token).await;
    hello(&mut guest, "phone").await;
    recv_t(&mut guest, "welcome").await;
    send(
        &mut host,
        json!({"t":"kick","member":format!("{}:phone", fx.guest_id)}),
    )
    .await;
    let removed = recv_t(&mut guest, "removed").await;
    assert!(removed["reason"].is_string());
    assert_eq!(recv(&mut guest).await, Value::Null, "then it closes");
}

#[tokio::test]
async fn a_closed_socket_leaves_the_member_offline() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let mut guest = dial(fx.addr, &fx.room, &fx.guest_token).await;
    hello(&mut guest, "phone").await;
    recv_t(&mut guest, "welcome").await;
    recv_t(&mut host, "members").await;
    guest.close(None).await.unwrap();
    for _ in 0..20 {
        let members = recv_t(&mut host, "members").await;
        let guest_row = members["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["user_id"] == fx.guest_id.as_str())
            .cloned();
        if guest_row.is_some_and(|m| m["connected"] == false) {
            return;
        }
    }
    panic!("the guest never went offline");
}

/// The value of a sample line in the `/metrics` text, if present.
fn sample(env: &Env, name: &str) -> Option<f64> {
    env.app
        .metrics
        .render()
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.parse().ok())
}

async fn eventually(env: &Env, name: &str, want: f64) {
    for _ in 0..200 {
        if sample(env, name) == Some(want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "{name} never reached {want}: {:?}\n{}",
        sample(env, name),
        env.app.metrics.render()
    );
}

#[tokio::test]
async fn room_and_device_gauges_follow_create_and_connect() {
    let fx = fixture().await;
    eventually(&fx._env, "kownip_lounge_rooms", 1.0).await;
    eventually(&fx._env, "kownip_lounge_connected_devices", 0.0).await;
    let (mut host, _) = fx.host().await;
    eventually(&fx._env, "kownip_lounge_connected_devices", 1.0).await;
    let mut guest = dial(fx.addr, &fx.room, &fx.guest_token).await;
    hello(&mut guest, "phone").await;
    recv_t(&mut guest, "welcome").await;
    eventually(&fx._env, "kownip_lounge_connected_devices", 2.0).await;
    guest.close(None).await.unwrap();
    eventually(&fx._env, "kownip_lounge_connected_devices", 1.0).await;
    host.close(None).await.unwrap();
    eventually(&fx._env, "kownip_lounge_connected_devices", 0.0).await;
}

#[tokio::test]
async fn reports_while_playing_feed_the_drift_histogram() {
    let fx = fixture().await;
    let (mut host, welcome) = fx.host().await;
    let now = welcome["server_now"].as_i64().unwrap();
    // Only a watching device's reports count.
    send(&mut host, json!({"t":"here"})).await;

    // Paused: a report is not drift.
    send(&mut host, json!({"t":"report","position_ms":900,"at":now})).await;
    send(&mut host, json!({"t":"ping","c0":1})).await;
    recv_t(&mut host, "pong").await;
    assert_eq!(
        sample(&fx._env, "kownip_lounge_drift_ms_count"),
        Some(0.0),
        "{}",
        fx._env.app.metrics.render()
    );

    let rev = welcome["room"]["rev"].as_u64().unwrap();
    send(&mut host, json!({"t":"play","seen_rev":rev})).await;
    let mut playing = None;
    for _ in 0..40 {
        let state = recv_t(&mut host, "state").await;
        if state["room"]["phase"] == "waiting" {
            let r = state["room"]["rev"].as_u64().unwrap();
            send(&mut host, json!({"t":"ready","rev":r,"position_ms":0})).await;
        }
        if state["room"]["phase"] == "playing" {
            playing = Some(state);
            break;
        }
    }
    let playing = playing.expect("the room never played");
    let at = playing["room"]["anchor"].as_i64().unwrap_or(now) + 1000;
    let expected = playing["room"]["position_ms"].as_i64().unwrap_or(0);
    // The host is still Joining, so a report is not drift yet.
    send(
        &mut host,
        json!({"t":"report","position_ms":expected,"at":at}),
    )
    .await;
    send(
        &mut host,
        json!({"t":"in_sync","position_ms":expected + 1000,"at":at}),
    )
    .await;
    // Two reports: 40 ms and 3000 ms off.
    send(
        &mut host,
        json!({"t":"report","position_ms":expected + 1040,"at":at}),
    )
    .await;
    send(
        &mut host,
        json!({"t":"report","position_ms":expected + 4000,"at":at}),
    )
    .await;
    eventually(&fx._env, "kownip_lounge_drift_ms_count", 2.0).await;
    let text = fx._env.app.metrics.render();
    assert!(
        text.contains("kownip_lounge_drift_ms_bucket{le=\"50\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("kownip_lounge_drift_ms_bucket{le=\"5000\"} 2"),
        "{text}"
    );
}

fn wire_examples() -> Value {
    serde_json::from_str(include_str!(
        "../../crates/playback/src/lounge/wire_examples.json"
    ))
    .expect("examples")
}

#[tokio::test]
async fn every_client_example_frame_is_accepted_by_a_live_room() {
    let fx = fixture().await;
    let examples = wire_examples();
    let client = examples["client"].as_object().unwrap();
    let mut ws = dial(fx.addr, &fx.room, &fx.host_token).await;
    send(&mut ws, client["hello"].clone()).await;
    let welcome = recv(&mut ws).await;
    assert_eq!(welcome["t"], "welcome", "{welcome}");
    assert_eq!(
        welcome["member_id"],
        format!(
            "{}:{}",
            fx.host_id,
            client["hello"]["device_id"].as_str().unwrap()
        )
    );

    // `hello` was the first frame; `leave` and `end` would end the test's room.
    let names: Vec<&String> = client
        .keys()
        .filter(|k| !matches!(k.as_str(), "hello" | "leave" | "end"))
        .collect();
    for chunk in names.chunks(15) {
        for name in chunk {
            send(&mut ws, client[name.as_str()].clone()).await;
        }
        // Stay under the message rate between the batches.
        tokio::time::sleep(Duration::from_millis(1_200)).await;
    }
    send(&mut ws, json!({"t":"ping","c0":1})).await;
    loop {
        let frame = recv(&mut ws).await;
        assert_ne!(frame, Value::Null, "the socket closed");
        if frame["t"] == "error" {
            let code = frame["code"].as_str().unwrap();
            assert!(
                !matches!(code, "bad_message" | "rate_limited"),
                "a client example was not understood: {frame}"
            );
        }
        if frame["t"] == "pong" {
            break;
        }
    }
}

#[tokio::test]
async fn a_set_settings_example_changes_the_room_and_the_state_follows_the_wire_format() {
    let fx = fixture().await;
    let examples = wire_examples();
    let (mut host, _) = fx.host().await;
    send(&mut host, examples["client"]["set_settings"].clone()).await;
    let state = loop {
        let frame = recv_t(&mut host, "state").await;
        if frame["room"]["settings"]["name"] == "Night 4242" {
            break frame;
        }
    };
    let want = &examples["client"]["set_settings"];
    let got = &state["room"]["settings"];
    for key in [
        "control",
        "stall_policy",
        "auto_next",
        "access",
        "max_members",
        "gate_timeout_ms",
    ] {
        assert_eq!(got[key], want[key], "{key}");
    }
    // The live frame has the same keys the shared example documents.
    let documented = &examples["server"]["state"]["room"];
    for key in documented.as_object().unwrap().keys() {
        if matches!(
            key.as_str(),
            "resume" | "deadline" | "acting_host" | "changed_by" | "up_next"
        ) {
            continue;
        }
        assert!(state["room"].get(key).is_some(), "room.{key} is missing");
    }
}

#[tokio::test]
async fn a_reconnect_gets_a_fresh_welcome_and_joins_through_joining() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let mut guest = dial(fx.addr, &fx.room, &fx.guest_token).await;
    hello(&mut guest, "phone").await;
    let first = recv_t(&mut guest, "welcome").await;
    guest.close(None).await.unwrap();

    // The room moves on while the guest is away.
    let rev = first["room"]["rev"].as_u64().unwrap();
    send(&mut host, json!({"t":"seek","position_ms":42_000})).await;
    loop {
        let state = recv_t(&mut host, "state").await;
        if state["room"]["rev"].as_u64().unwrap() > rev {
            break;
        }
    }

    let mut guest = dial(fx.addr, &fx.room, &fx.guest_token).await;
    hello(&mut guest, "phone").await;
    let again = recv_t(&mut guest, "welcome").await;
    assert_eq!(again["member_id"], first["member_id"]);
    assert!(
        again["room"]["rev"].as_u64().unwrap() > rev,
        "a fresh snapshot"
    );
    assert_eq!(again["room"]["position_ms"], 42_000);
    for _ in 0..20 {
        let members = recv_t(&mut host, "members").await;
        let row = members["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["user_id"] == fx.guest_id.as_str())
            .cloned();
        if let Some(row) = row.filter(|m| m["connected"] == true) {
            assert_eq!(row["gate"], "joining");
            return;
        }
    }
    panic!("the guest never came back");
}

#[tokio::test]
async fn end_closes_the_room_for_every_member_and_a_guest_cannot_send_it() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let mut guest = dial(fx.addr, &fx.room, &fx.guest_token).await;
    hello(&mut guest, "phone").await;
    recv_t(&mut guest, "welcome").await;
    send(&mut guest, json!({"t":"end"})).await;
    assert_eq!(recv_t(&mut guest, "error").await["code"], "not_allowed");
    send(&mut host, json!({"t":"end"})).await;
    assert_eq!(recv_t(&mut guest, "ended").await["reason"], "host_ended");
    assert_eq!(recv(&mut guest).await, Value::Null, "then it closes");
}

/// The guest joins on "phone" with the fixture's token, and the host sees it.
async fn guest_on(fx: &Fx, token: &str, device: &str) -> Ws {
    let mut ws = dial(fx.addr, &fx.room, token).await;
    hello(&mut ws, device).await;
    recv_t(&mut ws, "welcome").await;
    ws
}

/// The error and the 1008 close a socket gets when its session ends.
async fn assert_unauthenticated(ws: &mut Ws) {
    let frame = recv_t(ws, "error").await;
    assert_eq!(frame["code"], "unauthenticated", "{frame}");
    assert_eq!(closed_with(ws).await, Some(CloseCode::Policy));
}

/// Waits for the host's member list to show the guest offline.
async fn guest_goes_away(fx: &Fx, host: &mut Ws) {
    for _ in 0..30 {
        let members = recv_t(host, "members").await;
        let row = members["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["user_id"] == fx.guest_id.as_str())
            .cloned();
        if row.is_some_and(|m| m["connected"] == false) {
            return;
        }
    }
    panic!("the guest never went away");
}

/// The room goes on: the host still gets answers and the guest is a member.
async fn room_continues(fx: &Fx, host: &mut Ws) {
    send(host, json!({"t":"ping","c0":7})).await;
    assert_eq!(recv_t(host, "pong").await["c0"], 7);
    let (status, current, _) = fx
        ._env
        .call_with(
            Some(&fx.host_token),
            http::Method::GET,
            "/api/v1/admin/lounges",
            None,
        )
        .await;
    assert_eq!(status, 200, "{current}");
    let members = current["items"][0]["members"].as_array().unwrap();
    assert!(
        members.iter().any(|m| m["user_id"] == fx.guest_id.as_str()),
        "the guest stays a member: {current}"
    );
}

#[tokio::test]
async fn signing_out_closes_that_sessions_socket_and_the_member_goes_away() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let mut guest = guest_on(&fx, &fx.guest_token, "phone").await;
    let (status, _, _) = fx
        ._env
        .call_with(
            Some(&fx.guest_token),
            http::Method::POST,
            "/api/v1/auth/logout",
            None,
        )
        .await;
    assert_eq!(status, 204);
    assert_unauthenticated(&mut guest).await;
    guest_goes_away(&fx, &mut host).await;
    room_continues(&fx, &mut host).await;
    // The signed-out token cannot open a new socket either.
    let refused = dial_with(fx.addr, &fx.room, &fx.guest_token, None, None).await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn revoking_one_session_closes_only_its_sockets() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let users = &fx._env.app.users;
    let (session, _) = users
        .lookup_session(&fx.guest_token)
        .await
        .expect("session");
    let other = users
        .create_session(&fx.guest_id, moss_platform::timestamp::HOUR)
        .await
        .expect("second session");
    let mut phone = guest_on(&fx, &fx.guest_token, "phone").await;
    let mut tablet = guest_on(&fx, &other.token, "tablet").await;
    users.revoke_session(&session.id).await.expect("revoke");
    assert_unauthenticated(&mut phone).await;
    // The other session stays connected and keeps working.
    send(&mut tablet, json!({"t":"ping","c0":3})).await;
    assert_eq!(recv_t(&mut tablet, "pong").await["c0"], 3);
    room_continues(&fx, &mut host).await;
}

#[tokio::test]
async fn an_admin_resetting_the_password_closes_the_users_sockets() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let mut guest = guest_on(&fx, &fx.guest_token, "phone").await;
    let (status, body, _) = fx
        ._env
        .call(
            http::Method::PATCH,
            &format!("/api/v1/admin/users/{}", fx.guest_id),
            Some(json!({"password": "another correct horse"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_unauthenticated(&mut guest).await;
    guest_goes_away(&fx, &mut host).await;
    room_continues(&fx, &mut host).await;
}

#[tokio::test]
async fn disabling_the_user_closes_their_sockets() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let mut guest = guest_on(&fx, &fx.guest_token, "phone").await;
    let (status, body, _) = fx
        ._env
        .call(
            http::Method::PATCH,
            &format!("/api/v1/admin/users/{}", fx.guest_id),
            Some(json!({"disabled": true})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_unauthenticated(&mut guest).await;
    guest_goes_away(&fx, &mut host).await;
}

#[tokio::test]
async fn changing_the_password_keeps_the_session_that_changed_it() {
    let fx = fixture().await;
    let users = &fx._env.app.users;
    let other = users
        .create_session(&fx.guest_id, moss_platform::timestamp::HOUR)
        .await
        .expect("second session");
    let mut phone = guest_on(&fx, &fx.guest_token, "phone").await;
    let mut tablet = guest_on(&fx, &other.token, "tablet").await;
    let (status, body, _) = fx
        ._env
        .call_with(
            Some(&fx.guest_token),
            http::Method::POST,
            "/api/v1/auth/password",
            Some(json!({
                "current_password": "correct horse battery",
                "new_password": "a brand new horse staple",
            })),
        )
        .await;
    assert_eq!(status, 204, "{body}");
    assert_unauthenticated(&mut tablet).await;
    send(&mut phone, json!({"t":"ping","c0":4})).await;
    assert_eq!(recv_t(&mut phone, "pong").await["c0"], 4);
}

#[tokio::test]
async fn the_recheck_closes_a_socket_whose_session_ended_without_a_notice() {
    let fx = fixture().await;
    let users = &fx._env.app.users;
    let (session, _) = users
        .lookup_session(&fx.guest_token)
        .await
        .expect("session");
    let mut guest = guest_on(&fx, &fx.guest_token, "phone").await;
    // Revoke in the store, past the service, so nothing is announced.
    users
        .store()
        .revoke_session(&session.id, moss_platform::timestamp::Timestamp::now())
        .await
        .expect("revoke");
    // The database work is done; only the socket's timer is left to wait for.
    // Reading keeps the client answering the server's pings while time runs.
    tokio::time::pause();
    let mut frame = Value::Null;
    let read = async {
        while let Some(Ok(message)) = guest.next().await {
            if let Message::Text(text) = message {
                frame = serde_json::from_str(text.as_str()).unwrap();
                if frame["t"] == "error" {
                    break;
                }
            }
        }
    };
    tokio::time::timeout(moss_accounts::ws::SESSION_RECHECK * 2, read)
        .await
        .expect("the recheck did not close the socket");
    assert_eq!(frame["code"], "unauthenticated", "{frame}");
    assert_eq!(closed_with(&mut guest).await, Some(CloseCode::Policy));
}

#[tokio::test]
async fn here_away_and_clear_item_over_the_socket() {
    let fx = fixture().await;
    let (mut host, _) = fx.host().await;
    let mut guest = dial(fx.addr, &fx.room, &fx.guest_token).await;
    hello(&mut guest, "phone").await;
    recv_t(&mut guest, "welcome").await;

    let guest_watching = |members: &Value| {
        members["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["user_id"] == fx.guest_id.as_str())
            .map(|m| m["watching"].clone())
    };
    // A device starts not watching; `here` and `away` show in `members`.
    let mut seen = Vec::new();
    send(&mut guest, json!({"t":"here"})).await;
    send(&mut guest, json!({"t":"away"})).await;
    while seen.last() != Some(&json!(false)) || seen.len() < 3 {
        let members = recv_t(&mut host, "members").await;
        if let Some(w) = guest_watching(&members) {
            if seen.last() != Some(&w) {
                seen.push(w);
            }
        }
    }
    assert_eq!(seen, vec![json!(false), json!(true), json!(false)]);

    // A plain member may not stop the title; the host may.
    send(&mut guest, json!({"t":"clear_item"})).await;
    assert_eq!(recv_t(&mut guest, "error").await["code"], "not_allowed");
    send(&mut host, json!({"t":"clear_item"})).await;
    for ws in [&mut host, &mut guest] {
        let state = recv_t(ws, "state").await;
        assert_eq!(state["room"]["phase"], "idle", "{state}");
        assert!(state["room"]["item_id"].is_null(), "{state}");
        assert!(state["room"]["file_id"].is_null(), "{state}");
    }
}
