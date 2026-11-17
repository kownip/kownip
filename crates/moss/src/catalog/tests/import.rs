//! The folder-import tests of `internal/catalog/libraries`, ported:
//! `TestImportPreview`, `TestImportPreviewErrors`,
//! `TestImportPreviewRefusesRemote`, `TestImportLibraries`,
//! `TestImportLibrariesLimits` and `TestDetectShape`.

use std::path::Path;

use http::Method;
use serde_json::{json, Value};

use super::env;
use crate::catalog::{folderimport, Library, KIND_MOVIES};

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
async fn import_preview_refuses_remote() {
    // The harness has no peer information, so the request is not loopback; a
    // loopback peer is the case every other test covers.
    let env = env().await;
    let reply = env
        .call_remote(
            Method::GET,
            "/api/v1/libraries/import/preview?path=/",
            Some("root"),
            None,
        )
        .await;
    assert_eq!(
        reply.status,
        403,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(error_code(&reply), "loopback_only");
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

#[tokio::test]
async fn import_libraries_limits() {
    let env = env().await;
    for items in [
        json!([]),
        json!(vec![
            json!({});
            crate::catalog::libraries::MAX_IMPORT_ITEMS + 1
        ]),
    ] {
        let body = json!({ "items": items });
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
            400,
            "{}",
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(error_code(&reply), "invalid_items");
    }
}

#[tokio::test]
async fn detect_shape() {
    let env = env().await;
    let root = Tree::new();
    root.tree(
        1,
        &[
            "Media/Movies/Heat/Heat.mkv",
            "Media/Movies/Alien/Alien.mkv",
            "Media/Movies/Se7en/Se7en.mkv",
            "Media/TV/Lupin/Season 1/e.mkv",
            "Media/TV/Rome/Season 1/e.mkv",
            "OnlyMovies/Movies/Heat/Heat.mkv",
            "OnlyMovies/Movies/Alien/Alien.mkv",
            "Films/Heat/Heat.mkv",
            "Films/Alien/Alien.mkv",
            "Films/Se7en/Se7en.mkv",
            "TV/Lupin/Season 1/e.mkv",
            "TV/Rome/Season 1/e.mkv",
            "TV/Dexter/Season 1/e.mkv",
            "Show/Season 1/e.mkv",
            "Show/Season 2/e.mkv",
            "Empty/",
            "Mixed/Movies/Heat/Heat.mkv",
            "Mixed/Movies/Alien/Alien.mkv",
            "Mixed/TV/Lupin/Season 1/e.mkv",
            "Mixed/TV/Rome/Season 1/e.mkv",
            "Mixed/Loose/a.mkv",
            "Mixed/Loose/b.mkv",
            "Mixed/Loose/c.mkv",
        ],
    );
    let cases: &[(&str, &str, &str)] = &[
        ("Media", folderimport::SHAPE_COLLECTION, "shows"),
        ("OnlyMovies", folderimport::SHAPE_COLLECTION, "shows"),
        ("Films", folderimport::SHAPE_LIBRARY, "movies"),
        ("TV", folderimport::SHAPE_LIBRARY, "shows"),
        ("Show", folderimport::SHAPE_LIBRARY, "shows"),
        ("Empty", folderimport::SHAPE_EMPTY, ""),
        ("Mixed", folderimport::SHAPE_COLLECTION, ""),
    ];
    for (dir, shape, kind) in cases {
        let body = preview(&env, &root.join(dir)).await;
        assert_eq!(body["shape"], *shape, "{dir}");
        if !kind.is_empty() {
            assert_eq!(body["kind"], *kind, "{dir}");
        }
        assert_eq!(body["name"], *dir);
        let items = body["items"].as_array().expect("items");
        assert_eq!(
            *shape == folderimport::SHAPE_COLLECTION,
            !items.is_empty(),
            "{dir} items = {items:?}"
        );
    }
    // The odd folder out is offered, but not selected: the admin decides.
    for item in preview(&env, &root.join("Mixed")).await["items"]
        .as_array()
        .expect("items")
    {
        let recommended = item["recommended"].as_bool().expect("recommended");
        let want = item["name"] != "Loose";
        assert_eq!(recommended, want, "Mixed/{}", item["name"]);
        if !want {
            assert!(
                !item["note"].as_str().unwrap_or_default().is_empty(),
                "Mixed/{} has no note",
                item["name"]
            );
        }
    }
    let media = preview(&env, &root.join("Media")).await;
    let kinds = items_by_name(&media);
    assert_eq!(kinds["Movies"]["kind"], "movies");
    assert_eq!(kinds["TV"]["kind"], "shows");
    let _ = Path::new("/");
}
