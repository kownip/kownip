//! The Go tests of `internal/admin/fs`, ported.

use std::net::SocketAddr;
use std::path::Path;

use axum::body::Body;
use axum::extract::connect_info::ConnectInfo;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::Value;

use super::http::Handler;
use super::service::{parent_of as parent_of_path, Listing, Service, MAX_ENTRIES};
use crate::platform::api::Failure;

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

/// The error code of a failure, or `None` for an internal one.
fn api_code(failure: &Failure) -> Option<&str> {
    match failure {
        Failure::Api(error) => Some(error.code.as_str()),
        Failure::Internal(_) => None,
    }
}

fn names(entries: &[super::service::Entry]) -> Vec<String> {
    entries.iter().map(|e| e.name.clone()).collect()
}

#[test]
fn list_root() {
    let listing = Service::new(MAX_ENTRIES).list("/").expect("List(/)");
    assert_eq!(listing.path, "/");
    assert_eq!(listing.parent, None);
    for entry in &listing.entries {
        // Some top-level names are symlinks (/tmp on macOS), so compare with
        // the resolved form.
        let want = std::fs::canonicalize(format!("/{}", entry.name))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(entry.path, want, "entry {:?}", entry.name);
    }
}

#[test]
fn list_nested_directories_only() {
    let root = tree();
    let listing = Service::new(MAX_ENTRIES).list(&root.path()).expect("list");
    // file.txt and broken are skipped; link-file points at a file.
    assert_eq!(names(&listing.entries), ["a", "b", "link-dir"]);
    assert_eq!(listing.path, root.path());
    let want_parent = Path::new(&root.path())
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(listing.parent, Some(want_parent));
    assert!(!listing.truncated);

    let child = Service::new(MAX_ENTRIES)
        .list(&root.join("a"))
        .expect("list a");
    assert_eq!(names(&child.entries), ["nested"]);
    assert_eq!(child.entries[0].path, root.join("a/nested"));
}

#[test]
fn list_empty_directory_has_empty_slice() {
    let root = tree();
    let listing = Service::new(MAX_ENTRIES)
        .list(&root.join("b"))
        .expect("list b");
    assert!(listing.entries.is_empty());
}

#[test]
fn list_regular_file() {
    let root = tree();
    let Err(failure) = Service::new(MAX_ENTRIES).list(&root.join("file.txt")) else {
        panic!("a file was listed");
    };
    assert_eq!(api_code(&failure), Some("not_a_directory"));
    // A path that runs through a file also fails with ENOTDIR.
    let Err(failure) = Service::new(MAX_ENTRIES).list(&root.join("file.txt/x")) else {
        panic!("a path through a file was listed");
    };
    assert_eq!(api_code(&failure), Some("not_a_directory"));
}

#[test]
fn list_missing() {
    let root = tree();
    let Err(failure) = Service::new(MAX_ENTRIES).list(&root.join("nope")) else {
        panic!("a missing path was listed");
    };
    assert_eq!(api_code(&failure), Some("path_not_found"));
}

#[test]
fn list_invalid_path() {
    for p in ["srv/media", ".", "", "/tmp\0/x", "\0"] {
        let Err(failure) = Service::new(MAX_ENTRIES).list(p) else {
            panic!("{p:?} was listed");
        };
        assert_eq!(api_code(&failure), Some("invalid_path"), "{p:?}");
    }
}

#[test]
fn list_permission_denied() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tree();
    let locked = root.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Writing through a 0o000 directory works as root, so skip there.
    if std::fs::metadata(&locked).is_ok() && std::fs::read_dir(&locked).is_ok() {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        eprintln!("skip list_permission_denied: root reads any directory");
        return;
    }
    let result = Service::new(MAX_ENTRIES).list(&locked);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let Err(failure) = result else {
        panic!("a locked directory was listed");
    };
    assert_eq!(api_code(&failure), Some("permission_denied"));
}

#[test]
fn list_resolves_symlink_and_dot_dot() {
    let root = tree();
    let svc = Service::new(MAX_ENTRIES);

    // The link is followed to its target.
    let via_link = svc.list(&root.join("link-dir")).expect("via link");
    assert_eq!(via_link.path, root.join("a"));

    // .. after a symlink goes to the real parent (root), not the lexical one.
    let up = svc
        .list(&format!("{}/..", root.join("link-dir")))
        .expect("up");
    assert_eq!(up.path, root.path());

    // Plain .. resolves too.
    let plain = svc
        .list(&format!("{}/..", root.join("a/nested")))
        .expect("plain");
    assert_eq!(plain.path, root.join("a"));
}

#[test]
fn list_symlink_entry_carries_resolved_path() {
    let root = tree();
    let listing = Service::new(MAX_ENTRIES).list(&root.path()).expect("list");
    for entry in &listing.entries {
        if entry.name == "link-dir" {
            assert_eq!(entry.path, root.join("a"));
        }
    }
}

#[test]
fn list_sorted_by_name() {
    let root = TempDir::new();
    for name in ["charlie", "alpha", "bravo"] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    let listing = Service::new(MAX_ENTRIES).list(&root.path()).expect("list");
    assert_eq!(names(&listing.entries), ["alpha", "bravo", "charlie"]);
}

#[test]
fn list_entry_cap() {
    let root = TempDir::new();
    for name in ["a", "b", "c", "d"] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    // Files and broken links do not count toward the cap.
    std::fs::write(root.join("0-file"), b"x").unwrap();
    std::os::unix::fs::symlink(root.path.join("gone"), root.join("0-broken")).unwrap();

    let cases: &[(usize, &[&str], bool)] = &[
        (2, &["a", "b"], true),
        (3, &["a", "b", "c"], true),
        (4, &["a", "b", "c", "d"], false),
        (10, &["a", "b", "c", "d"], false),
    ];
    for (limit, want, truncated) in cases {
        let listing = Service::new(*limit).list(&root.path()).expect("list");
        assert_eq!(names(&listing.entries), *want, "limit {limit}");
        assert_eq!(listing.truncated, *truncated, "limit {limit}");
    }
}

#[test]
fn parent_of() {
    assert_eq!(parent_of_path("/"), None);
    assert_eq!(parent_of_path("/srv/media"), Some("/srv".to_string()));
    assert_eq!(parent_of_path("/srv"), Some("/".to_string()));
}

#[test]
fn path_error_internal() {
    let failure = super::service::path_error("/x", std::io::Error::other("disk on fire"));
    assert_eq!(api_code(&failure), None);
    assert!(failure.to_string().contains("disk on fire"), "{failure}");
}

// --- HTTP -------------------------------------------------------------

fn esc(path: &str) -> String {
    percent_encoding::utf8_percent_encode(path, percent_encoding::NON_ALPHANUMERIC).to_string()
}

fn request(query: &str, peer: Option<&str>) -> Request<Body> {
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/admin/fs{query}"))
        .body(Body::empty())
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(
        peer.unwrap_or("127.0.0.1:5555")
            .parse::<SocketAddr>()
            .unwrap(),
    ));
    request
}

async fn get(handler: &Handler, query: &str, peer: Option<&str>) -> (StatusCode, Value, Vec<u8>) {
    let response = handler.list(request(query, peer)).await;
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value, bytes.to_vec())
}

#[tokio::test]
async fn http_defaults_to_root() {
    let (status, body, _) = get(&Handler::new(), "", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["path"], "/");
    assert!(body["parent"].is_null());
    assert!(body["entries"].is_array(), "entries is null");
    assert!(body["truncated"].is_boolean());
}

#[tokio::test]
async fn http_shape() {
    let root = tree();
    let (status, _, raw) = get(
        &Handler::new(),
        &format!("?path={}", esc(&root.join("a"))),
        None,
    )
    .await;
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
async fn http_empty_entries_is_array() {
    let root = tree();
    let (_, body, raw) = get(
        &Handler::new(),
        &format!("?path={}", esc(&root.join("b"))),
        None,
    )
    .await;
    assert!(
        body["entries"].is_array(),
        "entries = null in {}",
        String::from_utf8_lossy(&raw)
    );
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
        let (status, body, _) = get(&Handler::new(), &format!("?path={}", esc(path)), None).await;
        assert_eq!(status, *want_status, "{name}");
        assert_eq!(body["error"]["code"], *code, "{name}");
    }

    // A 400 names the field and the rule.
    for (path, expected, got) in [
        ("srv/media".to_string(), "absolute_path", "invalid"),
        (String::new(), "absolute_path", "missing"),
        (root.join("file.txt"), "directory", "invalid"),
    ] {
        let (_, body, _) = get(&Handler::new(), &format!("?path={}", esc(&path)), None).await;
        assert_eq!(
            body["error"]["details"],
            serde_json::json!({"field": "path", "expected": expected, "got_kind": got}),
            "{path:?}"
        );
    }
}

#[tokio::test]
async fn http_loopback_only() {
    let (status, body, _) = get(&Handler::new(), "", Some("203.0.113.9:1234")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "loopback_only");
}

#[test]
fn peer_loopback() {
    use crate::admin::peer::host_is_loopback;
    for (addr, want) in [
        ("127.0.0.1", true),
        ("::1", true),
        ("localhost", true),
        ("203.0.113.9", false),
        ("10.0.0.2", false),
        ("not-an-address", false),
    ] {
        assert_eq!(host_is_loopback(addr), want, "{addr}");
    }
}

/// A `Listing` is comparable, so the value shape can be asserted directly.
#[test]
fn listing_is_comparable() {
    let listing = Listing::default();
    assert_eq!(listing.clone(), listing);
}
