//! The NFS export's settings through the whole app: turning it on needs a
//! usable mount key, the listener follows the settings at once, and its
//! state is the `export.nfs` server timer, as the spec documents.

use http::Method;
use serde_json::{json, Value};

use moss_files::serve::nfs;
use moss_platform::config::nfs::{DEFAULT_PORT, ENABLED_KEY, MOUNT_KEY_KEY, PORT_KEY};

use super::app_tests::{new_env, str_at};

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

/// The `export.nfs` timer's listener in a schedules answer.
fn listener(body: &Value) -> Value {
    body["items"]
        .as_array()
        .and_then(|items| items.iter().find(|s| s["id"] == json!(nfs::SCHEDULE_ID)))
        .map(|s| s["listener"].clone())
        .unwrap_or_else(|| panic!("no {} timer: {body}", nfs::SCHEDULE_ID))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_export_needs_a_key_and_listens_when_turned_on() {
    let env = new_env().await;
    let spec = spec();

    // Off by default, and not listening.
    let body = env
        .contract_call(&spec, SCHEDULES_OP, SCHEDULES, None, 200)
        .await;
    let status = listener(&body);
    assert_eq!(status["listening"], json!(false), "{status}");
    assert_eq!(status["port"], json!(DEFAULT_PORT), "{status}");
    assert_eq!(status["error"], Value::Null, "{status}");

    // On without a key, or with a key that does not exist: refused, and
    // nothing stored.
    for patch in [
        json!({ENABLED_KEY: "true"}),
        json!({ENABLED_KEY: "true", MOUNT_KEY_KEY: "no-such-key"}),
        json!({MOUNT_KEY_KEY: "no-such-key"}),
    ] {
        let (status, body, _) = env.call(Method::PATCH, CONFIG, Some(patch.clone())).await;
        assert_eq!(status, 400, "{patch} -> {body}");
        assert_eq!(str_at(&body, &["error", "code"]), "invalid_value", "{body}");
        assert_eq!(
            str_at(&body, &["error", "details", "key"]),
            MOUNT_KEY_KEY,
            "{patch} -> {body}"
        );
    }
    assert_eq!(env.app.nfs.settings(), nfs::Settings::default());

    let admin_id = env.user_id("admin").await;
    let (status, created, _) = env
        .call(
            Method::POST,
            "/api/v1/admin/access-keys",
            Some(json!({"name": "Mount", "user_id": admin_id})),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    let key = str_at(&created, &["id"]).to_string();
    let port = free_port();
    let (status, body, _) = env
        .call(
            Method::PATCH,
            CONFIG,
            Some(json!({
                MOUNT_KEY_KEY: key,
                PORT_KEY: port,
                ENABLED_KEY: "true",
            })),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    // The change runs on a task; this waits for it.
    env.app.nfs.apply().await;
    let body = env
        .contract_call(&spec, SCHEDULES_OP, SCHEDULES, None, 200)
        .await;
    let status = listener(&body);
    assert_eq!(status["listening"], json!(true), "{status}");
    assert_eq!(status["port"], json!(port), "{status}");
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
    // The listener has exactly the fields the spec's ListenerStatus lists.
    let mut got: Vec<String> = status
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    got.sort();
    assert_eq!(
        got,
        spec_keys(
            &spec,
            &["components", "schemas", "ListenerStatus", "properties"]
        )
    );

    let (status, body, _) = env
        .call(Method::PATCH, CONFIG, Some(json!({ENABLED_KEY: "false"})))
        .await;
    assert_eq!(status, 200, "{body}");
    env.app.nfs.apply().await;
    let body = env
        .contract_call(&spec, SCHEDULES_OP, SCHEDULES, None, 200)
        .await;
    assert_eq!(listener(&body)["listening"], json!(false), "{body}");
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    env.app.nfs.close().await;
}

fn spec() -> serde_yaml::Value {
    let raw = std::fs::read_to_string(super::tests::SPEC_PATH).expect("read spec");
    serde_yaml::from_str(&raw).expect("parse spec")
}

/// The sorted keys of the mapping at `path` in `spec`.
fn spec_keys(spec: &serde_yaml::Value, path: &[&str]) -> Vec<String> {
    let mut node = spec;
    for part in path {
        node = &node[*part];
    }
    let mut keys: Vec<String> = node
        .as_mapping()
        .map(|m| {
            m.keys()
                .filter_map(|k| k.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    keys.sort();
    keys
}
