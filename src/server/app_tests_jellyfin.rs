//! The listener for Jellyfin apps through the whole app: the settings start,
//! move and stop it at once, its state is the `export.jellyfin` server timer,
//! and the port answers as Jellyfin does.

use http::Method;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use moss_jellyfin::listener::SCHEDULE_ID;
use moss_platform::config::jellyfin::{DEFAULT_PORT, ENABLED_KEY, PORT_KEY};

use super::app_tests::new_env;

const CONFIG: &str = "/api/v1/admin/config";
const SCHEDULES_OP: &str = "GET /api/v1/admin/schedules";
const SCHEDULES: &str = "/api/v1/admin/schedules";

/// A port nothing listens on now.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

/// The `export.jellyfin` timer's listener in a schedules answer.
fn listener(body: &Value) -> Value {
    body["items"]
        .as_array()
        .and_then(|items| items.iter().find(|s| s["id"] == json!(SCHEDULE_ID)))
        .map(|s| s["listener"].clone())
        .unwrap_or_else(|| panic!("no {SCHEDULE_ID} timer: {body}"))
}

/// Sends one HTTP/1.1 request to `port` on this machine and answers the
/// status and the body.
async fn http(port: u16, method: &str, path: &str, headers: &str, body: &str) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("read");
    let status = answer
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = answer
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    (status, body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_listener_follows_the_settings_live() {
    let env = new_env().await;
    let spec = spec();

    // Off by default, and not listening.
    let body = env
        .contract_call(&spec, SCHEDULES_OP, SCHEDULES, None, 200)
        .await;
    let status = listener(&body);
    assert_eq!(status["listening"], json!(false), "{status}");
    assert_eq!(status["port"], json!(DEFAULT_PORT), "{status}");

    // On.
    let port = free_port();
    let (status, body, _) = env
        .call(
            Method::PATCH,
            CONFIG,
            Some(json!({ PORT_KEY: port, ENABLED_KEY: "true" })),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    // The change runs on a task; this waits for it.
    env.app.jellyfin.apply().await;
    let body = env
        .contract_call(&spec, SCHEDULES_OP, SCHEDULES, None, 200)
        .await;
    let status = listener(&body);
    assert_eq!(status["listening"], json!(true), "{status}");
    assert_eq!(status["port"], json!(port), "{status}");

    // The port answers as Jellyfin, with the stored server id.
    let (status, body) = http(port, "GET", "/emby/system/info/public", "", "").await;
    assert_eq!(status, 200, "{body}");
    let info: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(info["ProductName"], json!("Jellyfin Server"));
    let id = info["Id"].as_str().expect("id").to_string();
    assert_eq!(id.len(), 32);
    assert_eq!(
        moss_platform::server_values::server_id(&env.app.db)
            .await
            .unwrap(),
        id
    );
    // A user of the app signs in with the app's sign-in service.
    env.app
        .users
        .create("viewer", "", "correct horse battery", false)
        .await
        .expect("user");
    let (status, body) = http(
        port,
        "POST",
        "/Users/AuthenticateByName",
        "X-Emby-Authorization: MediaBrowser Client=\"Infuse-Direct\", Device=\"Apple TV\", DeviceId=\"tv-1\", Version=\"7.8\"\r\nContent-Type: application/json\r\n",
        r#"{"Username":"viewer","Pw":"correct horse battery"}"#,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let signed_in: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(signed_in["ServerId"], json!(id));
    assert_eq!(
        signed_in["SessionInfo"]["RemoteEndPoint"],
        json!("127.0.0.1")
    );
    let token = signed_in["AccessToken"].as_str().expect("token");
    let (status, body) = http(
        port,
        "GET",
        "/Users/Me",
        &format!("X-Emby-Token: {token}\r\n"),
        "",
    )
    .await;
    assert_eq!(status, 200, "{body}");

    // A new port moves it.
    let moved = free_port();
    let (status, body, _) = env
        .call(Method::PATCH, CONFIG, Some(json!({ PORT_KEY: moved })))
        .await;
    assert_eq!(status, 200, "{body}");
    env.app.jellyfin.apply().await;
    assert_eq!(env.app.jellyfin.status().port, moved);
    assert_eq!(http(moved, "GET", "/System/Ping", "", "").await.0, 200);
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());

    // Off.
    let (status, body, _) = env
        .call(Method::PATCH, CONFIG, Some(json!({ ENABLED_KEY: "false" })))
        .await;
    assert_eq!(status, 200, "{body}");
    env.app.jellyfin.apply().await;
    let body = env
        .contract_call(&spec, SCHEDULES_OP, SCHEDULES, None, 200)
        .await;
    assert_eq!(listener(&body)["listening"], json!(false), "{body}");
    assert!(std::net::TcpStream::connect(("127.0.0.1", moved)).is_err());
    env.app.jellyfin.close().await;
}

fn spec() -> serde_yaml::Value {
    let raw = std::fs::read_to_string(super::tests::SPEC_PATH).expect("read spec");
    serde_yaml::from_str(&raw).expect("parse spec")
}
