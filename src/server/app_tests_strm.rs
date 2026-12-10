//! The `.strm` export through the whole app: what wakes it (scan, delete,
//! rename, move, key revoke, a setting change), the checks a settings PATCH
//! runs, the rebuild endpoint and the status in the schedules list.

use http::Method;
use serde_json::{json, Value};

use moss_files::jobs::strm;
use moss_platform::timestamp::Timestamp;

use super::app_tests::{new_env, str_at, Env};

const CONFIG: &str = "/api/v1/admin/config";
const KEYS: &str = "/api/v1/admin/access-keys";
const REBUILD: &str = "/api/v1/admin/exports/strm/rebuild";
const REBUILD_OP: &str = "POST /api/v1/admin/exports/strm/rebuild";

/// A movie library with one file on disk; returns the library, movie and
/// file ids.
async fn library_with_file(env: &Env, rel: &str) -> (String, String, String) {
    let library_id = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let library = env
        .app
        .store
        .get_library(&library_id)
        .await
        .expect("library");
    std::fs::write(std::path::Path::new(&library.root_path).join(rel), b"movie").expect("write");
    let mut movie = moss_catalog::Movie {
        library_id: library_id.clone(),
        title: "Heat".to_string(),
        sort_title: "heat".to_string(),
        ..moss_catalog::Movie::default()
    };
    env.app.store.create_movie(&mut movie).await.expect("movie");
    let mut file = moss_catalog::VideoFile {
        owner_kind: moss_catalog::OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library_id.clone(),
        rel_path: rel.to_string(),
        size: 5,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        ..moss_catalog::VideoFile::default()
    };
    env.app
        .store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    (library_id, movie.id, file.id)
}

/// Creates an access key for `admin`; returns its id.
async fn admin_key(env: &Env) -> String {
    let admin = env.user_id("admin").await;
    let (status, body, _) = env
        .call(
            Method::POST,
            KEYS,
            Some(json!({"name": "Jellyfin", "user_id": admin})),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    str_at(&body, &["id"]).to_string()
}

/// Polls until the export was woken more than `before` times.
async fn woken_after(env: &Env, before: u64, what: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while env.app.export_strm.wake_count() <= before {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} did not wake the export"
        );
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    }
}

fn error_code(body: &Value) -> &str {
    str_at(body, &["error", "code"])
}

#[tokio::test]
async fn a_scan_wakes_the_export() {
    let env = new_env().await;
    let (library, _) = env.new_library(&["Tiny Film (2020).mkv"]).await;
    let scan = format!("/api/v1/libraries/{library}/scan");
    for round in 0..2 {
        // The second scan finds nothing new: the after-scan hook alone
        // wakes the export.
        let before = env.app.export_strm.wake_count();
        let (status, _, _) = env.call(Method::POST, &scan, None).await;
        assert_eq!(status, 202);
        env.wait_state(&scan, "completed").await;
        woken_after(&env, before, &format!("scan {round}")).await;
    }
}

#[tokio::test]
async fn catalog_changes_wake_the_export() {
    let env = new_env().await;
    let before = env.app.export_strm.wake_count();
    let (library, movie, file) = library_with_file(&env, "Heat (1995).mkv").await;
    woken_after(&env, before, "a new library and file").await;

    let before = env.app.export_strm.wake_count();
    let renamed = env
        .app
        .store
        .rename_video_file(&file, "Heat (1995).mkv", "Heat.mkv")
        .await
        .expect("rename");
    assert!(renamed);
    woken_after(&env, before, "a rename").await;

    let other = env
        .create_library("More films", moss_catalog::KIND_MOVIES)
        .await;
    let before = env.app.export_strm.wake_count();
    let moved = env
        .app
        .store
        .move_video_file(&file, &library, "Heat.mkv", &other, "Heat.mkv")
        .await
        .expect("move");
    assert!(moved);
    woken_after(&env, before, "a move").await;

    let before = env.app.export_strm.wake_count();
    env.app
        .store
        .delete_movie(&movie, &[])
        .await
        .expect("delete movie");
    woken_after(&env, before, "a deleted movie").await;

    let before = env.app.export_strm.wake_count();
    let (status, body, _) = env
        .call(
            Method::DELETE,
            &format!("/api/v1/libraries/{library}"),
            None,
        )
        .await;
    assert_eq!(status, 204, "{body}");
    woken_after(&env, before, "a deleted library").await;
}

#[tokio::test]
async fn revoking_a_key_wakes_the_export() {
    let env = new_env().await;
    let id = admin_key(&env).await;
    let before = env.app.export_strm.wake_count();
    let (status, _, _) = env
        .call(Method::DELETE, &format!("{KEYS}/{id}"), None)
        .await;
    assert_eq!(status, 204);
    woken_after(&env, before, "a revoke").await;
}

/// Each change to which libraries a user can see wakes the export: library
/// grants, user roles, a role deleted, the admin and disabled flags.
#[tokio::test]
async fn access_changes_wake_the_export() {
    let mut env = new_env().await;
    env.sign_in("carol", false).await;
    let carol = env.user_id("carol").await;
    let library = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let role = env.new_role("family").await;

    let changes = [
        (
            "library access",
            Method::PUT,
            format!("/api/v1/admin/libraries/{library}/access"),
            json!({"role_ids": [], "user_ids": [carol]}),
        ),
        (
            "user roles",
            Method::PUT,
            format!("/api/v1/admin/users/{carol}/roles"),
            json!({"role_ids": [role]}),
        ),
        (
            "admin flag",
            Method::PATCH,
            format!("/api/v1/admin/users/{carol}"),
            json!({"is_admin": true}),
        ),
        (
            "disabled flag",
            Method::PATCH,
            format!("/api/v1/admin/users/{carol}"),
            json!({"disabled": true}),
        ),
    ];
    for (what, method, path, body) in changes {
        let before = env.app.export_strm.wake_count();
        let (status, reply, _) = env.call(method, &path, Some(body)).await;
        assert!((200..300).contains(&status), "{what}: {status} {reply}");
        woken_after(&env, before, what).await;
    }

    let before = env.app.export_strm.wake_count();
    let (status, reply, _) = env
        .call(Method::DELETE, &format!("/api/v1/admin/roles/{role}"), None)
        .await;
    assert_eq!(status, 204, "{reply}");
    woken_after(&env, before, "a deleted role").await;
}

/// Revoking a library from the export key's user removes that library's
/// `.strm` files on the debounced pass, with no rebuild and no hourly run.
#[tokio::test]
async fn revoking_a_library_removes_its_files() {
    let mut env = new_env().await;
    env.sign_in("carol", false).await;
    let carol = env.user_id("carol").await;
    let (library, _, _) = library_with_file(&env, "Heat (1995).mkv").await;
    let access = format!("/api/v1/admin/libraries/{library}/access");
    let (status, body, _) = env
        .call(
            Method::PUT,
            &access,
            Some(json!({"role_ids": [], "user_ids": [carol]})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body, _) = env
        .call(
            Method::POST,
            KEYS,
            Some(json!({"name": "Jellyfin", "user_id": carol})),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    let key = str_at(&body, &["id"]).to_string();
    let dir = env.scratch_dir("export");
    let (status, body, _) = env
        .call(
            Method::PATCH,
            CONFIG,
            Some(json!({
                strm::DIR_KEY: dir,
                strm::KEY_KEY: key,
                strm::BASE_URL_KEY: "https://media.example.com",
                strm::FILES_KEY: "all",
                strm::ENABLED_KEY: "true",
            })),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body, _) = env.call(Method::POST, REBUILD, None).await;
    assert_eq!(status, 202, "{body}");
    env.wait_state(
        &format!("/api/v1/jobs/{}", str_at(&body, &["id"])),
        "completed",
    )
    .await;
    let strm_file = dir.join("Films").join("Heat (1995).strm");
    assert!(strm_file.is_file(), "carol's library was not exported");

    let before = env.app.export_strm.wake_count();
    let (status, body, _) = env
        .call(
            Method::PUT,
            &access,
            Some(json!({"role_ids": [], "user_ids": []})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    woken_after(&env, before, "a revoked library").await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while strm_file.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the revoked library's .strm file is still there"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_setting_change_is_applied_and_wakes_the_export() {
    let env = new_env().await;
    let id = admin_key(&env).await;
    let dir = env.scratch_dir("export");
    let before = env.app.export_strm.wake_count();
    let (status, body, _) = env
        .call(
            Method::PATCH,
            CONFIG,
            Some(json!({
                // Stored canonical: no `.`, no trailing slash, no symlinks.
                strm::DIR_KEY: format!("{}/./", dir.display()),
                strm::KEY_KEY: id,
                strm::BASE_URL_KEY: "https://media.example.com",
                strm::FILES_KEY: "all",
                strm::ENABLED_KEY: "true",
            })),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    woken_after(&env, before, "a setting change").await;
    let settings = env.app.export_strm.settings();
    assert!(settings.enabled);
    let canonical = std::fs::canonicalize(&dir).expect("canonical");
    assert_eq!(settings.dir, canonical.to_string_lossy());
    let (_, body, _) = env.call(Method::GET, CONFIG, None).await;
    let stored = body["items"]
        .as_array()
        .and_then(|items| items.iter().find(|i| i["key"] == json!(strm::DIR_KEY)))
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        stored["value"],
        json!(canonical.to_string_lossy()),
        "{stored}"
    );
    assert_eq!(settings.key, id);
    assert_eq!(settings.base_url, "https://media.example.com");
    assert_eq!(settings.files, strm::Files::All);

    // The public URL is the fallback base, so it wakes the export too.
    let before = env.app.export_strm.wake_count();
    let (status, body, _) = env
        .call(
            Method::PATCH,
            CONFIG,
            Some(json!({"KOWNIP_SERVER_PUBLIC_URL": "https://other.example.com"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    woken_after(&env, before, "a public URL change").await;
    assert_eq!(
        env.app.export_strm.settings().public_url,
        "https://other.example.com"
    );
}

#[tokio::test]
async fn a_bad_export_setting_is_refused_and_not_stored() {
    let env = new_env().await;
    let id = admin_key(&env).await;
    let (_, root) = env.new_library(&[]).await;
    let inside = std::path::Path::new(&root).join("export");
    let revoked = admin_key(&env).await;
    let (status, _, _) = env
        .call(Method::DELETE, &format!("{KEYS}/{revoked}"), None)
        .await;
    assert_eq!(status, 204);
    let foreign = env.scratch_dir("foreign");
    std::fs::write(foreign.join("movie.mkv"), b"x").expect("write");
    let dir = env.scratch_dir("export");
    let link = env.scratch_dir("links").join("into-library");
    std::os::unix::fs::symlink(&root, &link).expect("symlink");

    for (patch, key) in [
        (json!({strm::DIR_KEY: "relative/export"}), strm::DIR_KEY),
        (json!({strm::DIR_KEY: inside}), strm::DIR_KEY),
        (json!({strm::DIR_KEY: foreign}), strm::DIR_KEY),
        (json!({strm::DIR_KEY: link}), strm::DIR_KEY),
        (
            json!({strm::DIR_KEY: format!("{}/new/../export", dir.display())}),
            strm::DIR_KEY,
        ),
        (json!({strm::KEY_KEY: "no-such-key"}), strm::KEY_KEY),
        (json!({strm::KEY_KEY: revoked}), strm::KEY_KEY),
        (json!({strm::FILES_KEY: "some"}), strm::FILES_KEY),
        // On with no base URL and no public URL.
        (
            json!({strm::DIR_KEY: dir, strm::KEY_KEY: id, strm::ENABLED_KEY: "true"}),
            strm::BASE_URL_KEY,
        ),
        // On with no folder.
        (
            json!({strm::KEY_KEY: id, strm::BASE_URL_KEY: "https://m.example.com",
                   strm::ENABLED_KEY: "true"}),
            strm::DIR_KEY,
        ),
    ] {
        let (status, body, _) = env.call(Method::PATCH, CONFIG, Some(patch.clone())).await;
        assert_eq!(status, 400, "{patch} -> {body}");
        assert_eq!(error_code(&body), "invalid_value", "{patch} -> {body}");
        assert_eq!(
            str_at(&body, &["error", "details", "key"]),
            key,
            "{patch} -> {body}"
        );
    }
    assert_eq!(env.app.export_strm.settings(), strm::Settings::default());
    let (_, body, _) = env.call(Method::GET, CONFIG, None).await;
    for item in body["items"].as_array().expect("items") {
        let key = item["key"].as_str().unwrap_or_default();
        if key.starts_with(strm::KEY_PREFIX) {
            assert_eq!(item["source"], json!("default"), "{key} was stored: {item}");
        }
    }
}

#[tokio::test]
async fn rebuild_is_admin_only_and_refused_while_off() {
    let mut env = new_env().await;
    let user = env.sign_in("viewer", false).await;
    let (status, body, _) = env.call_with(None, Method::POST, REBUILD, None).await;
    assert_eq!(status, 401, "{body}");
    let (status, body, _) = env
        .call_with(Some(&user), Method::POST, REBUILD, None)
        .await;
    assert_eq!(status, 403, "{body}");
    let body = env
        .contract_call(&spec(), REBUILD_OP, REBUILD, None, 409)
        .await;
    assert_eq!(error_code(&body), "export_off");
}

#[tokio::test]
async fn rebuild_writes_the_files_and_reports_the_status() {
    let env = new_env().await;
    let (_, _, file) = library_with_file(&env, "Heat (1995).mkv").await;
    let id = admin_key(&env).await;
    let dir = env.scratch_dir("export");
    let (status, body, _) = env
        .call(
            Method::PATCH,
            CONFIG,
            Some(json!({
                strm::DIR_KEY: dir,
                strm::KEY_KEY: id,
                strm::BASE_URL_KEY: "https://media.example.com",
                strm::FILES_KEY: "all",
                strm::ENABLED_KEY: "true",
            })),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    let spec = spec();
    let started = env
        .contract_call(&spec, REBUILD_OP, REBUILD, None, 202)
        .await;
    assert_eq!(str_at(&started, &["kind"]), strm::KIND);
    // A second request is accepted too: it joins the pass that is queued or
    // running, or starts one after it.
    let (status, body, headers) = env.call(Method::POST, REBUILD, None).await;
    assert_eq!(status, 202, "{body}");
    let job = format!("/api/v1/jobs/{}", str_at(&body, &["id"]));
    assert_eq!(
        headers
            .get(http::header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some(job.as_str())
    );
    let done = env.wait_state(&job, "completed").await;
    assert_eq!(str_at(&done, &["kind"]), strm::KIND);

    let strm_file = dir.join("Films").join("Heat (1995).strm");
    let text = std::fs::read_to_string(&strm_file).expect("strm file");
    assert!(
        text.starts_with(&format!("https://media.example.com/x/{id}/")),
        "{text}"
    );
    assert!(text.contains(&file), "{text}");
    assert!(text.ends_with('\n'), "{text:?}");
    assert!(dir.join(strm::FOLDER_MARKER).is_file());

    let body = env
        .contract_call(
            &spec,
            "GET /api/v1/admin/schedules",
            "/api/v1/admin/schedules",
            None,
            200,
        )
        .await;
    let schedule = body["items"]
        .as_array()
        .and_then(|items| items.iter().find(|s| s["id"] == json!(strm::SCHEDULE_ID)))
        .cloned()
        .unwrap_or_else(|| panic!("no {} schedule: {body}", strm::SCHEDULE_ID));
    assert_eq!(schedule["status"]["state"], json!("ok"), "{schedule}");
    assert_eq!(schedule["status"]["errors"], json!(0), "{schedule}");
    assert!(schedule["last_run"].is_string(), "{schedule}");
    // The status has exactly the fields the spec's RunStatus lists.
    let mut got: Vec<String> = schedule["status"]
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    got.sort();
    assert_eq!(
        got,
        spec_keys(&spec, &["components", "schemas", "RunStatus", "properties"])
    );
}

/// The keys in moss-files are copies of the settings registry's: each names the
/// setting it says, and the prefix takes exactly the export's settings.
#[test]
fn the_setting_keys_are_the_registrys() {
    use strm::{
        BASE_URL_KEY, DIR_KEY, ENABLED_KEY, FILES_KEY, KEY_KEY, KEY_PREFIX, PUBLIC_URL_KEY,
    };
    let named = [
        (ENABLED_KEY, "admin.settings.export.strm.enabled"),
        (DIR_KEY, "admin.settings.export.strm.dir"),
        (KEY_KEY, "admin.settings.export.strm.key"),
        (BASE_URL_KEY, "admin.settings.export.strm.base_url"),
        (FILES_KEY, "admin.settings.export.strm.files"),
        (PUBLIC_URL_KEY, "admin.settings.server.public_url"),
    ];
    let registry = moss_config::settings();
    for (key, name) in named {
        let setting = registry.iter().find(|s| s.key == key);
        assert_eq!(setting.map(|s| s.name.as_str()), Some(name), "{key}");
    }
    let prefixed: Vec<&str> = registry
        .iter()
        .map(|s| s.key.as_str())
        .filter(|key| key.starts_with(KEY_PREFIX))
        .collect();
    assert_eq!(
        prefixed,
        [ENABLED_KEY, DIR_KEY, KEY_KEY, BASE_URL_KEY, FILES_KEY]
    );
}

/// Every export setting is in the spec's `ConfigPatch`, and the schedule
/// lists its status.
#[test]
fn spec_documents_the_export() {
    let spec = spec();
    let patch = spec_keys(
        &spec,
        &["components", "schemas", "ConfigPatch", "properties"],
    );
    let writable: Vec<String> = moss_config::settings()
        .into_iter()
        .filter(|s| s.writable && s.key.starts_with(strm::KEY_PREFIX))
        .map(|s| s.key.clone())
        .collect();
    assert_eq!(writable.len(), 5, "{writable:?}");
    for key in &writable {
        assert!(patch.contains(key), "ConfigPatch has no {key}");
    }
    let schedule = spec_keys(&spec, &["components", "schemas", "Schedule", "properties"]);
    assert!(schedule.contains(&"status".to_string()), "{schedule:?}");
    let codes = &spec["paths"][REBUILD]["post"]["responses"];
    for code in ["202", "401", "403", "409"] {
        assert!(
            !codes[code].is_null(),
            "{REBUILD_OP} does not document {code}"
        );
    }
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
