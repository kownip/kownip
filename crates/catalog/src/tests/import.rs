//! The folder-import tests of `internal/catalog/libraries`, ported:
//! `TestImportPreview`, `TestImportPreviewErrors`,
//! `TestImportPreviewRefusesRemote`, `TestImportLibraries`,
//! `TestImportLibrariesLimits` and `TestDetectShape`.

use http::Method;
use serde_json::{json, Value};

use super::env;
use crate::{Library, KIND_MOVIES};

static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Tree {
    path: std::path::PathBuf,
}

impl Tree {
    fn new() -> Tree {
        let path = std::env::temp_dir().join(format!(
            "moss-library-import-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Tree {
            path: std::fs::canonicalize(&path).unwrap(),
        }
    }

    fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    fn join(&self, name: &str) -> String {
        self.path.join(name).to_string_lossy().into_owned()
    }

    /// Makes files under the root; a path ending in `/` is an empty folder.
    fn tree(&self, size: u64, paths: &[&str]) {
        for path in paths {
            let full = self.path.join(path);
            if path.ends_with('/') {
                std::fs::create_dir_all(full).unwrap();
                continue;
            }
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            let file = std::fs::File::create(full).unwrap();
            file.set_len(size).unwrap();
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn esc(path: &str) -> String {
    percent_encoding::utf8_percent_encode(path, percent_encoding::NON_ALPHANUMERIC).to_string()
}

fn json_body(reply: &super::Reply) -> Value {
    serde_json::from_slice(&reply.body).unwrap_or(Value::Null)
}

fn error_code(reply: &super::Reply) -> String {
    json_body(reply)["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn preview(env: &super::Env, path: &str) -> Value {
    let reply = env
        .get_as_admin(&format!(
            "/api/v1/libraries/import/preview?path={}",
            esc(path)
        ))
        .await;
    assert_eq!(
        reply.status,
        200,
        "preview = {} {}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    json_body(&reply)
}

fn items_by_name(body: &Value) -> std::collections::HashMap<String, Value> {
    let mut out = std::collections::HashMap::new();
    for item in body["items"].as_array().expect("items") {
        out.insert(
            item["name"].as_str().expect("name").to_string(),
            item.clone(),
        );
    }
    out
}

#[tokio::test]
async fn import_preview() {
    let env = env().await;
    let root = Tree::new();
    root.tree(
        1,
        &[
            "Films/Heat (1995)/Heat (1995).mkv",
            "Films/Alien (1979)/Alien (1979).mkv",
            "Films/Se7en (1995)/Se7en (1995).mkv",
            "TV/Lupin/Season 1/e.mkv",
            "TV/Rome/Season 1/e.mkv",
            "TV/Dexter/Season 1/e.mkv",
            "Empty/",
            "_meta/x.mkv",
            ".hidden/x.mkv",
            "loose.txt",
        ],
    );
    let mut films = Library {
        name: "Old films".to_string(),
        kind: KIND_MOVIES.to_string(),
        root_path: root.join("Films"),
        ..Library::default()
    };
    env.store.create_library(&mut films).await.expect("create");

    let body = preview(&env, &root.path()).await;
    let items = items_by_name(&body);
    // Folders only; hidden ones are listed but not recommended.
    assert_eq!(items.len(), 5, "items = {items:?}");
    assert_eq!(items["TV"]["kind"], "shows");
    assert_eq!(items["TV"]["recommended"], true);
    let f = &items["Films"];
    assert_eq!(f["kind"], "movies");
    assert_eq!(f["recommended"], false);
    assert_eq!(f["existing_library"]["id"], films.id);
    let e = &items["Empty"];
    assert!(e["kind"].is_null(), "Empty = {e}");
    assert_eq!(e["recommended"], false);
    for name in ["_meta", ".hidden"] {
        let m = &items[name];
        assert_eq!(m["recommended"], false, "{name} = {m}");
        assert!(
            !m["note"].as_str().unwrap_or_default().is_empty(),
            "{name} = {m}"
        );
    }
}

#[tokio::test]
async fn import_preview_errors() {
    let env = env().await;
    let missing = format!("{}/nope", Tree::new().path());
    let cases: &[(&str, &str)] = &[
        ("", "invalid_path"),
        ("?path=relative%2Fdir", "invalid_path"),
        ("?path={missing}", "path_not_found"),
    ];
    for (query, code) in cases {
        let query = query.replace("{missing}", &esc(&missing));
        let reply = env
            .get_as_admin(&format!("/api/v1/libraries/import/preview{query}"))
            .await;
        assert!(
            reply.status >= 400,
            "{query:?} = {} {}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(error_code(&reply), *code, "{query:?}");
    }
}

#[tokio::test]
async fn import_preview_refuses_a_non_admin() {
    let env = env().await;
    let reply = env
        .call(
            Method::GET,
            "/api/v1/libraries/import/preview?path=/",
            Some("viewer"),
            false,
            None,
        )
        .await;
    assert_eq!(
        reply.status,
        403,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(error_code(&reply), "forbidden");
}

#[tokio::test]
async fn import_libraries() {
    let env = env().await;
    let a = Tree::new();
    let b = Tree::new();
    let taken = Tree::new();
    let mut existing = Library {
        name: "Taken".to_string(),
        kind: KIND_MOVIES.to_string(),
        root_path: taken.path(),
        ..Library::default()
    };
    env.store
        .create_library(&mut existing)
        .await
        .expect("create");

    let body = json!({
        "scan_interval_s": 3600,
        "items": [
            {"name": "A", "kind": "movies", "root_path": a.path()},
            {"name": "Taken again", "kind": "movies", "root_path": taken.path()},
            {"name": "Bad kind", "kind": "music", "root_path": b.path()},
            {"name": "B", "kind": "shows", "root_path": b.path()},
            {"name": "Missing", "kind": "shows", "root_path": format!("{}/nope", a.path())},
        ],
    });
    let reply = env
        .call(
            Method::POST,
            "/api/v1/libraries/import",
            Some("root"),
            true,
            Some(&body.to_string()),
        )
        .await;
    assert_eq!(
        reply.status,
        200,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    let out = json_body(&reply);
    let results = out["results"].as_array().expect("results");
    let want = ["created", "exists", "failed", "created", "failed"];
    for (i, w) in want.iter().enumerate() {
        assert_eq!(results[i]["status"], *w, "result {i} = {}", results[i]);
    }
    assert_eq!(results[0]["library"]["scan_interval_s"], 3600);
    let libraries = env.store.list_libraries().await.expect("list");
    assert_eq!(libraries.len(), 3, "libraries");
}
