//! The Go tests of `internal/admin/fs`, ported.

use std::sync::Arc;

use axum::body::Body;
use axum::handler::Handler as _;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::Value;

use super::http::Handler;

static TEMP_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct TempDir {
    path: std::path::PathBuf,
}

impl TempDir {
    fn new() -> TempDir {
        let path = std::env::temp_dir().join(format!(
            "moss-fs-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TempDir {
            path: std::fs::canonicalize(&path).unwrap(),
        }
    }

    fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    fn join(&self, name: &str) -> String {
        self.path.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // A directory a test made unreadable must be opened up before cleanup.
        let _ = std::fs::set_permissions(
            &self.path,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        );
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The fixture tree:
///
///     root/a/nested/       directory
///     root/b/              directory
///     root/file.txt        regular file
///     root/link-dir -> a   symlink to a directory
///     root/link-file -> file.txt
///     root/broken -> gone  dangling symlink
fn tree() -> TempDir {
    use std::os::unix::fs::PermissionsExt as _;
    let root = TempDir::new();
    for dir in ["a/nested", "b"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    std::fs::write(root.join("file.txt"), b"x").unwrap();
    let mut permissions = std::fs::metadata(root.join("a")).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(root.join("a"), permissions).unwrap();
    std::os::unix::fs::symlink(root.join("a"), root.join("link-dir")).unwrap();
    std::os::unix::fs::symlink(root.join("file.txt"), root.join("link-file")).unwrap();
    std::os::unix::fs::symlink(root.path.join("gone"), root.join("broken")).unwrap();
    root
}

// --- HTTP -------------------------------------------------------------

fn esc(path: &str) -> String {
    percent_encoding::utf8_percent_encode(path, percent_encoding::NON_ALPHANUMERIC).to_string()
}

fn request(query: &str) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/admin/fs{query}"))
        .body(Body::empty())
        .unwrap()
}

async fn get(query: &str) -> (StatusCode, Value, Vec<u8>) {
    let response = super::http::list
        .call(request(query), Arc::new(Handler::new()))
        .await;
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value, bytes.to_vec())
}

#[tokio::test]
async fn http_defaults_to_root() {
    let (status, body, _) = get("").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["path"], "/");
    assert!(body["parent"].is_null());
    assert!(body["entries"].is_array(), "entries is null");
    assert!(body["truncated"].is_boolean());
}

#[tokio::test]
async fn http_shape() {
    let root = tree();
    let (status, _, raw) = get(&format!("?path={}", esc(&root.join("a")))).await;
    assert_eq!(status, StatusCode::OK);
    let want = format!(
        r#"{{"path":"{}","parent":"{}","entries":[{{"name":"nested","path":"{}"}}],"truncated":false}}"#,
        root.join("a"),
        root.path(),
        root.join("a/nested")
    );
    assert_eq!(String::from_utf8_lossy(&raw).trim_end(), want);
}

#[tokio::test]
async fn http_errors() {
    let root = tree();
    let cases: &[(&str, String, StatusCode, &str)] = &[
        (
            "relative",
            "srv/media".to_string(),
            StatusCode::BAD_REQUEST,
            "invalid_path",
        ),
        (
            "empty",
            String::new(),
            StatusCode::BAD_REQUEST,
            "invalid_path",
        ),
        (
            "NUL",
            "/tmp\0".to_string(),
            StatusCode::BAD_REQUEST,
            "invalid_path",
        ),
        (
            "missing",
            root.join("nope"),
            StatusCode::NOT_FOUND,
            "path_not_found",
        ),
        (
            "regular file",
            root.join("file.txt"),
            StatusCode::BAD_REQUEST,
            "not_a_directory",
        ),
    ];
    for (name, path, want_status, code) in cases {
        let (status, body, _) = get(&format!("?path={}", esc(path))).await;
        assert_eq!(status, *want_status, "{name}");
        assert_eq!(body["error"]["code"], *code, "{name}");
    }

    // A 400 names the field and the rule.
    for (path, expected, got) in [
        ("srv/media".to_string(), "absolute_path", "invalid"),
        (String::new(), "absolute_path", "missing"),
        (root.join("file.txt"), "directory", "invalid"),
    ] {
        let (_, body, _) = get(&format!("?path={}", esc(&path))).await;
        assert_eq!(
            body["error"]["details"],
            serde_json::json!({"field": "path", "expected": expected, "got_kind": got}),
            "{path:?}"
        );
    }
}

#[tokio::test]
async fn http_refuses_a_non_admin() {
    use tower::ServiceExt as _;
    let mut mux = moss_platform::api::Mux::new();
    Handler::new().routes(&mut mux);
    let mut request = request("");
    moss_platform::identity::with_user(
        request.extensions_mut(),
        moss_platform::identity::User {
            id: "u1".to_string(),
            username: "viewer".to_string(),
            display_name: "Viewer".to_string(),
            is_admin: false,
        },
    );
    let response = mux.router().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"]["code"], "forbidden");
}
