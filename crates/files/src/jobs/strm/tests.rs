//! The `.strm` export: the folder pass, the settings check, the status and
//! the debounced timer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use moss_catalog::Store;
use moss_platform::db::dbtest::TestDb;
use moss_platform::paths::BoxFuture;
use moss_platform::timestamp::Timestamp;
use tokio_util::sync::CancellationToken;

/// Library roots from a list a test may change.
struct Roots(std::sync::Mutex<Vec<String>>);

impl LibraryRoots for Roots {
    fn root_paths(&self) -> BoxFuture<'_, Result<Vec<String>, String>> {
        let roots = self.0.lock().expect("roots").clone();
        Box::pin(async move { Ok(roots) })
    }
}

/// Libraries per user; every other user sees none.
struct Grants(HashMap<String, Vec<String>>);

#[async_trait::async_trait]
impl identity::Access for Grants {
    async fn libraries(&self, user_id: &str) -> Result<Vec<String>, identity::Error> {
        Ok(self.0.get(user_id).cloned().unwrap_or_default())
    }
}

/// Two users (`u-admin`, an admin, and `u-bob`, who may see only "Films"),
/// "Films" with a file on disk (`Heat.mkv`) and a stream marker
/// (`Alien.kownip-stream`), "Shows" with a file on disk (`Lost.mkv`), and
/// an export into a folder that does not exist yet.
struct Fixture {
    db: TestDb,
    store: Arc<Store>,
    keys: Keys,
    roots: Arc<Roots>,
    films_root: tempfile::TempDir,
    _shows_root: tempfile::TempDir,
    data: tempfile::TempDir,
    out: tempfile::TempDir,
    films: String,
    heat: String,
}

impl Fixture {
    async fn new() -> Fixture {
        let db = moss_platform::db::dbtest::open_test_db().await;
        for (id, username, admin) in [("u-admin", "admin", true), ("u-bob", "bob", false)] {
            db.db()
                .query(
                    "INSERT INTO users (id, username, display_name, is_admin, created_at, updated_at) \
                     VALUES (?, ?, ?, ?, 0, 0)",
                )
                .bind(id)
                .bind(username)
                .bind(username)
                .bind(admin)
                .execute(db.db())
                .await
                .expect("user");
        }
        let store = Arc::new(Store::new(db.db().clone()));
        let films_root = tempfile::tempdir().expect("root");
        let shows_root = tempfile::tempdir().expect("root");
        let films = add_library(&store, "Films", films_root.path()).await;
        let shows = add_library(&store, "Shows", shows_root.path()).await;
        let heat = add_file(&store, &films, films_root.path(), "Heat.mkv").await;
        add_file(&store, &films, films_root.path(), "Alien.kownip-stream").await;
        add_file(&store, &shows, shows_root.path(), "Lost.mkv").await;
        let roots = Arc::new(Roots(std::sync::Mutex::new(vec![
            films_root.path().to_string_lossy().into_owned(),
            shows_root.path().to_string_lossy().into_owned(),
        ])));
        Fixture {
            keys: Keys::new(db.db().clone()),
            db,
            store,
            roots,
            films_root,
            _shows_root: shows_root,
            data: tempfile::tempdir().expect("data"),
            out: tempfile::tempdir().expect("out"),
            films,
            heat,
        }
    }

    /// The export folder.
    fn dir(&self) -> PathBuf {
        self.out.path().join("strm")
    }

    async fn key(&self, user_id: &str) -> Credential {
        let (key, secret) = self
            .keys
            .create("jellyfin", user_id, Timestamp(1))
            .await
            .expect("key");
        Credential {
            id: key.id,
            key: crate::keys::MacKey::of(&secret),
        }
    }

    /// Settings that turn the export on for `key`.
    fn settings(&self, key: &Credential, files: Files) -> Settings {
        Settings {
            enabled: true,
            dir: self.dir().to_string_lossy().into_owned(),
            key: key.id.clone(),
            base_url: String::new(),
            public_url: "https://media.example".to_string(),
            files,
        }
    }

    fn export(&self, settings: Settings) -> Arc<Export> {
        let grants = Grants(HashMap::from([(
            "u-bob".to_string(),
            vec![self.films.clone()],
        )]));
        Arc::new(
            Export::new(
                self.db.db().clone(),
                Arc::clone(&self.roots) as Arc<dyn LibraryRoots>,
                self.data.path().to_string_lossy().into_owned(),
                settings,
            )
            .with_access(Arc::new(grants)),
        )
    }

    /// Every file below the export folder, `/`-separated, with its content;
    /// folders end in `/`.
    fn files(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        list(&self.dir(), "", &mut out);
        out
    }
}

fn list(dir: &Path, rel: &str, out: &mut BTreeMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(dir.join(rel)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        if entry.file_type().expect("type").is_dir() {
            out.insert(format!("{child}/"), String::new());
            list(dir, &child, out);
        } else {
            out.insert(
                child,
                std::fs::read_to_string(entry.path()).unwrap_or_default(),
            );
        }
    }
}

async fn add_library(store: &Store, name: &str, root: &Path) -> String {
    let mut library = moss_catalog::Library {
        name: name.to_string(),
        kind: moss_catalog::KIND_MOVIES.to_string(),
        root_path: root.to_string_lossy().into_owned(),
        ..moss_catalog::Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    library.id
}

/// A movie with one file `rel` in `library`; returns the file id.
async fn add_file(store: &Store, library: &str, root: &Path, rel: &str) -> String {
    std::fs::write(root.join(rel), rel.as_bytes()).expect("write");
    let mut movie = moss_catalog::Movie {
        library_id: library.to_string(),
        title: rel.to_string(),
        sort_title: rel.to_string(),
        ..moss_catalog::Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    let mut file = moss_catalog::VideoFile {
        owner_kind: moss_catalog::OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.to_string(),
        rel_path: rel.to_string(),
        size: rel.len() as i64,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        ..moss_catalog::VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    file.id
}

/// The `.strm` content for `file_id` at export path `path`.
fn content(key: &Credential, file_id: &str, path: &str, base: &str) -> String {
    let entry = Entry {
        file_id: file_id.to_string(),
        path: path.to_string(),
        size: 0,
        modified: Timestamp(0),
        version: String::new(),
        library_id: String::new(),
        on_demand: false,
    };
    format!("{}\n", crate::url_for(key, &entry, base))
}

async fn file_id(f: &Fixture, rel: &str) -> String {
    f.db.db()
        .query("SELECT id FROM video_files WHERE rel_path = ?")
        .bind(rel)
        .fetch_one(f.db.db())
        .await
        .expect("file")
        .get("id")
        .expect("id")
}

#[test]
fn the_strm_name_replaces_the_extension() {
    assert_eq!(strm_path("Films/Heat (1995).mkv"), "Films/Heat (1995).strm");
    assert_eq!(strm_path("Films/Heat.1995.mkv"), "Films/Heat.1995.strm");
    assert_eq!(strm_path("Films/Heat"), "Films/Heat.strm");
    assert_eq!(strm_path("Films/.hidden"), "Films/.hidden.strm");
    assert_eq!(strm_path("a.b/Heat"), "a.b/Heat.strm");
}

#[tokio::test]
async fn on_demand_writes_only_the_streamed_files_with_their_url() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::OnDemand));

    let outcome = export.run_once().await;
    assert_eq!(outcome.state, "ok", "{outcome:?}");
    assert_eq!((outcome.written, outcome.removed), (1, 0));
    let alien = file_id(&f, "Alien.kownip-stream").await;
    let files = f.files();
    assert_eq!(
        files.keys().cloned().collect::<Vec<_>>(),
        vec![FOLDER_MARKER, "Films/", "Films/Alien.strm"]
    );
    assert_eq!(
        files["Films/Alien.strm"],
        content(&key, &alien, "Films/Alien.mkv", "https://media.example")
    );

    // A second pass with nothing changed writes nothing.
    let again = export.run_once().await;
    assert_eq!((again.state, again.written, again.removed), ("ok", 0, 0));
}

#[tokio::test]
async fn all_writes_every_file_the_key_user_may_see() {
    let f = Fixture::new().await;
    let admin = f.key("u-admin").await;
    let export = f.export(f.settings(&admin, Files::All));
    let outcome = export.run_once().await;
    assert_eq!((outcome.state, outcome.written), ("ok", 3), "{outcome:?}");
    let files = f.files();
    for path in ["Films/Alien.strm", "Films/Heat.strm", "Shows/Lost.strm"] {
        assert!(files.contains_key(path), "{path} in {files:?}");
    }
    assert_eq!(
        files["Films/Heat.strm"],
        content(&admin, &f.heat, "Films/Heat.mkv", "https://media.example")
    );

    // Bob may not see "Shows": switching the key drops it and rewrites the rest.
    let bob = f.key("u-bob").await;
    export.set_setting(KEY_KEY, &bob.id);
    let outcome = export.run_once().await;
    assert_eq!((outcome.written, outcome.removed), (2, 1), "{outcome:?}");
    let files = f.files();
    assert!(!files.contains_key("Shows/Lost.strm"));
    assert!(
        !files.contains_key("Shows/"),
        "the emptied folder is removed"
    );
    assert_eq!(
        files["Films/Heat.strm"],
        content(&bob, &f.heat, "Films/Heat.mkv", "https://media.example")
    );
}

#[tokio::test]
async fn a_changed_base_url_rewrites_the_files() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    export.run_once().await;

    export.set_setting(BASE_URL_KEY, "http://10.0.0.2:8080");
    let outcome = export.run_once().await;
    assert_eq!((outcome.written, outcome.removed), (3, 0), "{outcome:?}");
    assert_eq!(
        f.files()["Films/Heat.strm"],
        content(&key, &f.heat, "Films/Heat.mkv", "http://10.0.0.2:8080")
    );
}

#[tokio::test]
async fn stale_files_and_their_empty_folders_go_and_foreign_files_stay() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    export.run_once().await;

    let dir = f.dir();
    std::fs::create_dir_all(dir.join("Films/Old/Deeper")).expect("dir");
    std::fs::write(dir.join("Films/Old/Deeper/Gone.strm"), "x").expect("stale");
    std::fs::write(dir.join("Films/.kownip-tmp-Crash.strm"), "x").expect("temp");
    std::fs::write(dir.join("Films/poster.jpg"), "jpg").expect("foreign");
    std::fs::create_dir_all(dir.join("Extras")).expect("dir");
    std::fs::write(dir.join("Extras/notes.txt"), "mine").expect("foreign");
    std::fs::create_dir_all(dir.join("Empty")).expect("dir");
    f.store
        .mark_file_removed(&f.heat, Timestamp(5))
        .await
        .expect("remove");

    let outcome = export.run_once().await;
    assert_eq!((outcome.written, outcome.removed), (0, 3), "{outcome:?}");
    let files = f.files();
    assert!(!files.contains_key("Films/Heat.strm"), "the removed file");
    assert!(!files.contains_key("Films/Old/"), "emptied folders go");
    assert!(!files.contains_key("Films/.kownip-tmp-Crash.strm"));
    assert_eq!(files["Films/poster.jpg"], "jpg");
    assert_eq!(files["Extras/notes.txt"], "mine");
    assert!(
        files.contains_key("Empty/"),
        "a folder it did not empty stays"
    );
    assert!(files.contains_key(FOLDER_MARKER));
}

#[tokio::test]
async fn a_foreign_folder_is_refused_and_left_alone() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    std::fs::create_dir_all(f.dir()).expect("dir");
    std::fs::write(f.dir().join("Movie.strm"), "theirs").expect("foreign");
    let export = f.export(f.settings(&key, Files::All));

    let outcome = export.run_once().await;
    assert_eq!(outcome.state, "error");
    assert!(
        outcome.message.contains("not a kownip export folder"),
        "{outcome:?}"
    );
    let files = f.files();
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files["Movie.strm"], "theirs");

    // The settings check refuses it too.
    let refused = export.check(&export.settings()).await.unwrap_err();
    assert_eq!(refused.0, DIR_KEY);
}

#[tokio::test]
async fn an_empty_existing_folder_is_taken_and_marked() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    std::fs::create_dir_all(f.dir()).expect("dir");
    let export = f.export(f.settings(&key, Files::OnDemand));
    assert_eq!(export.run_once().await.state, "ok");
    assert!(f.files().contains_key(FOLDER_MARKER));
}

#[tokio::test]
async fn a_revoked_key_writes_nothing_and_keeps_the_folder() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    export.run_once().await;
    let before = f.files();

    f.keys.revoke(&key.id, Timestamp(2)).await.expect("revoke");
    std::fs::remove_file(f.dir().join("Films/Heat.strm")).expect("rm");
    let outcome = export.run_once().await;
    assert_eq!(outcome.state, "error");
    assert!(outcome.message.contains("revoked"), "{outcome:?}");
    assert_eq!((outcome.written, outcome.removed), (0, 0));
    let mut expected = before;
    expected.remove("Films/Heat.strm");
    assert_eq!(
        f.files(),
        expected,
        "nothing new is written, nothing removed"
    );
}

#[tokio::test]
async fn off_writes_nothing() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let mut settings = f.settings(&key, Files::All);
    settings.enabled = false;
    let export = f.export(settings);
    let outcome = export.run_once().await;
    assert_eq!(outcome.state, "off");
    assert!(!f.dir().exists());
}

#[tokio::test]
async fn a_folder_that_became_a_library_is_refused_at_the_run() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    f.roots
        .0
        .lock()
        .expect("roots")
        .push(f.out.path().to_string_lossy().into_owned());
    let outcome = export.run_once().await;
    assert_eq!(outcome.state, "error");
    assert!(
        outcome.message.contains("inside a library folder"),
        "{outcome:?}"
    );
    assert!(!f.dir().exists());
}

#[tokio::test]
async fn two_files_with_one_strm_name_keep_the_first_and_report_the_other() {
    let f = Fixture::new().await;
    add_file(&f.store, &f.films, f.films_root.path(), "Heat.mp4").await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    let outcome = export.run_once().await;
    assert_eq!(outcome.state, "error");
    assert_eq!(outcome.errors.len(), 1, "{outcome:?}");
    assert!(outcome.errors[0].contains("Films/Heat.strm"));
    assert!(f.files().contains_key("Films/Heat.strm"));
}

#[tokio::test]
async fn the_status_reaches_the_schedules() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    let schedules = Arc::new(Registry::new());
    schedules.register(
        SCHEDULE_ID,
        "Write .strm files",
        &moss_platform::schedule::Schedule::Every(EVERY),
        true,
    );
    export.set_schedules(Arc::clone(&schedules));
    export.run_once().await;
    let status = |schedules: &Registry| {
        schedules
            .snapshot()
            .into_iter()
            .find(|s| s.id == SCHEDULE_ID)
            .expect("schedule")
    };
    let entry = status(&schedules);
    assert!(entry.last_run.is_some());
    assert_eq!(
        entry.status,
        Some(RunStatus {
            state: "ok",
            message: "Wrote 3 and removed 0 files; 0 failed.".to_string(),
            files_written: 3,
            files_removed: 0,
            errors: 0,
        })
    );

    f.keys.revoke(&key.id, Timestamp(2)).await.expect("revoke");
    export.run_once().await;
    let entry = status(&schedules).status.expect("status");
    assert_eq!(entry.state, "error");
    assert_eq!((entry.files_written, entry.files_removed), (0, 0));

    export.set_setting(ENABLED_KEY, "false");
    export.run_once().await;
    assert_eq!(status(&schedules).status.expect("status").state, "off");
    let json = serde_json::to_value(status(&schedules)).expect("json");
    assert_eq!(json["status"]["state"], "off");
    assert_eq!(json["status"]["files_written"], 0);
}

#[tokio::test]
async fn requests_that_queue_behind_a_pass_share_the_next() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    export.requested.store(3, Ordering::SeqCst);
    assert!(export.run_request(1).await.is_some());
    assert!(
        export.run_request(2).await.is_none(),
        "covered by the pass for 1"
    );
    assert!(export.run_request(3).await.is_none());
    export.requested.store(4, Ordering::SeqCst);
    assert!(export.run_request(4).await.is_some());
}

// --- settings check -------------------------------------------------------

#[tokio::test]
async fn the_check_refuses_bad_folders() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    let films = f.films_root.path().to_string_lossy().into_owned();
    let data = f.data.path().to_string_lossy().into_owned();
    let cases = [
        (
            format!("{films}/strm"),
            "must not be inside a library folder",
        ),
        (films.clone(), "must not be inside a library folder"),
        (
            Path::new(&films)
                .parent()
                .expect("parent")
                .to_string_lossy()
                .into_owned(),
            "must not contain the data folder",
        ),
        (format!("{data}/strm"), "must not be inside the data folder"),
        ("relative/strm".to_string(), "must be an absolute path"),
    ];
    for (dir, why) in cases {
        let mut settings = f.settings(&key, Files::All);
        settings.dir = dir.clone();
        assert_eq!(
            export.check(&settings).await,
            Err((DIR_KEY.to_string(), why.to_string())),
            "{dir}"
        );
    }
    assert_eq!(export.check(&f.settings(&key, Files::All)).await, Ok(()));
}

/// The folder is checked as the kernel will see it: symlinks and `..`
/// in the part that exists are resolved before the containment checks, and
/// a `..` below a missing folder is refused.
#[tokio::test]
async fn the_check_runs_on_the_real_path() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    let films = std::fs::canonicalize(f.films_root.path()).expect("films");
    let out = f.out.path().to_string_lossy().into_owned();
    let link = f.out.path().join("into-films");
    std::os::unix::fs::symlink(&films, &link).expect("symlink");
    let dangling = f.out.path().join("dangling");
    std::os::unix::fs::symlink(films.join("not-yet"), &dangling).expect("symlink");
    let real_out = std::fs::canonicalize(f.out.path()).expect("out");
    // `out`, then `..` back up to `/`, then `path`.
    let up = |path: &Path| {
        let depth = real_out.components().count() - 1;
        format!("{out}{}{}", "/..".repeat(depth), path.display())
    };
    let cases = [
        (
            link.to_string_lossy().into_owned(),
            "must not be inside a library folder".to_string(),
        ),
        (
            format!("{}/strm", link.display()),
            "must not be inside a library folder".to_string(),
        ),
        // `..` through folders that exist: resolved, then refused.
        (
            up(&films.join("strm")),
            "must not be inside a library folder".to_string(),
        ),
        // `..` below a folder that does not exist: refused as it stands.
        (
            format!(
                "{out}/missing/..{}",
                up(&films.join("strm")).replacen(&out, "", 1)
            ),
            "must not use .. below a folder that does not exist yet".to_string(),
        ),
        (
            format!("{}/strm", dangling.display()),
            format!(
                "{} is a broken symbolic link",
                real_out.join("dangling").display()
            ),
        ),
    ];
    for (dir, why) in cases {
        let mut settings = f.settings(&key, Files::All);
        settings.dir = dir.clone();
        assert_eq!(
            export.check(&settings).await,
            Err((DIR_KEY.to_string(), why)),
            "{dir}"
        );
    }
}

#[test]
fn the_folder_is_stored_canonical() {
    let out = tempfile::tempdir().expect("out");
    let real = std::fs::canonicalize(out.path()).expect("out");
    let want = real.join("strm").to_string_lossy().into_owned();
    let base = out.path().to_string_lossy().into_owned();
    for raw in [
        format!("{base}/strm"),
        format!("{base}/strm/"),
        format!("{base}/./strm/."),
        format!("{base}//strm"),
        format!("{base}/sub/../strm"),
    ] {
        if raw.contains("sub/") {
            std::fs::create_dir_all(out.path().join("sub")).expect("sub");
        }
        assert_eq!(check_dir(&raw, &[], ""), Ok(want.clone()), "{raw}");
    }
}

/// The keys here are copies of the settings registry's: each names the
/// setting it says, and the prefix takes exactly the export's settings.
#[test]
fn the_setting_keys_are_the_registrys() {
    let named = [
        (ENABLED_KEY, "admin.settings.export.strm.enabled"),
        (DIR_KEY, "admin.settings.export.strm.dir"),
        (KEY_KEY, "admin.settings.export.strm.key"),
        (BASE_URL_KEY, "admin.settings.export.strm.base_url"),
        (FILES_KEY, "admin.settings.export.strm.files"),
        (PUBLIC_URL_KEY, "admin.settings.server.public_url"),
    ];
    let registry = moss_platform::config::settings::settings();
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

#[tokio::test]
async fn the_check_refuses_a_folder_that_holds_a_library() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let parent = tempfile::tempdir().expect("parent");
    let inner = parent.path().join("Movies");
    std::fs::create_dir_all(&inner).expect("dir");
    f.roots
        .0
        .lock()
        .expect("roots")
        .push(inner.to_string_lossy().into_owned());
    let export = f.export(f.settings(&key, Files::All));
    let mut settings = f.settings(&key, Files::All);
    settings.dir = parent.path().to_string_lossy().into_owned();
    assert_eq!(
        export.check(&settings).await,
        Err((
            DIR_KEY.to_string(),
            "must not contain a library folder".to_string()
        ))
    );
}

#[tokio::test]
async fn the_check_refuses_an_unknown_or_revoked_key() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    let mut settings = f.settings(&key, Files::All);
    settings.key = "nope".to_string();
    assert_eq!(
        export.check(&settings).await.unwrap_err(),
        (KEY_KEY.to_string(), "no access key has this id".to_string())
    );
    f.keys.revoke(&key.id, Timestamp(2)).await.expect("revoke");
    assert_eq!(
        export
            .check(&f.settings(&key, Files::All))
            .await
            .unwrap_err(),
        (KEY_KEY.to_string(), "the access key is revoked".to_string())
    );
}

#[tokio::test]
async fn turning_it_on_needs_a_folder_a_key_and_a_base_url() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(Settings::default());
    let full = f.settings(&key, Files::All);

    let mut no_base = full.clone();
    no_base.public_url.clear();
    assert_eq!(export.check(&no_base).await.unwrap_err().0, BASE_URL_KEY);
    let mut own_base = no_base.clone();
    own_base.base_url = "http://10.0.0.2:8080".to_string();
    assert_eq!(export.check(&own_base).await, Ok(()));

    let mut no_dir = full.clone();
    no_dir.dir.clear();
    assert_eq!(export.check(&no_dir).await.unwrap_err().0, DIR_KEY);
    let mut no_key = full.clone();
    no_key.key.clear();
    assert_eq!(export.check(&no_key).await.unwrap_err().0, KEY_KEY);

    // Off, half-filled settings may be stored.
    let mut off = no_base;
    off.enabled = false;
    off.dir.clear();
    assert_eq!(export.check(&off).await, Ok(()));
}

// --- the timer ------------------------------------------------------------

/// Runs [`pass_timer`] with a run counter; returns the counter, the wake and
/// the cancel token.
fn counted_timer() -> (Arc<AtomicU64>, Arc<Notify>, CancellationToken) {
    let runs = Arc::new(AtomicU64::new(0));
    let wake = Arc::new(Notify::new());
    let cancel = CancellationToken::new();
    let counter = Arc::clone(&runs);
    tokio::spawn(
        pass_timer(Arc::clone(&wake)).run(None, cancel.clone(), move |_| {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        }),
    );
    (runs, wake, cancel)
}

/// Lets the spawned timer reach its next wait.
async fn settle() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn wakes_are_debounced_into_one_run() {
    let (runs, wake, cancel) = counted_timer();
    settle().await;
    assert_eq!(runs.load(Ordering::SeqCst), 1, "a run at start");

    for _ in 0..5 {
        wake.notify_one();
        settle().await;
        tokio::time::advance(std::time::Duration::from_secs(2)).await;
        settle().await;
    }
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "still within 5 s of the last wake"
    );
    tokio::time::advance(DEBOUNCE).await;
    settle().await;
    assert_eq!(runs.load(Ordering::SeqCst), 2, "one run for the burst");

    tokio::time::advance(std::time::Duration::from_secs(30)).await;
    settle().await;
    assert_eq!(runs.load(Ordering::SeqCst), 2, "no wake, no run");
    cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn a_steady_stream_of_wakes_runs_after_the_cap() {
    let (runs, wake, cancel) = counted_timer();
    settle().await;
    for _ in 0..40 {
        wake.notify_one();
        settle().await;
        tokio::time::advance(std::time::Duration::from_secs(2)).await;
        settle().await;
    }
    // 80 s of wakes 2 s apart: one run at the 60 s cap, then a new burst.
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    tokio::time::advance(DEBOUNCE).await;
    settle().await;
    assert_eq!(runs.load(Ordering::SeqCst), 3);
    cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn the_timer_runs_every_hour() {
    let (runs, _wake, cancel) = counted_timer();
    settle().await;
    tokio::time::advance(EVERY.std()).await;
    settle().await;
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    cancel.cancel();
}

// --- timed passes (question 29 (a)) ------------------------------------------

/// A scheduler with the export's kind, running until the token is cancelled.
fn running_scheduler(
    f: &Fixture,
    export: &Arc<Export>,
) -> (
    Arc<Scheduler>,
    CancellationToken,
    tokio::task::JoinHandle<()>,
) {
    let s = Arc::new(Scheduler::new(
        Arc::new(tasks::Store::new(f.db.db().clone())),
        tasks::Options::default(),
    ));
    register(&s, export).expect("register");
    let token = CancellationToken::new();
    let run = {
        let (s, token) = (Arc::clone(&s), token.clone());
        tokio::spawn(async move {
            s.run(token).await.expect("run");
        })
    };
    (s, token, run)
}

async fn jobs(s: &Scheduler) -> Vec<Job> {
    s.store().list_jobs(&[]).await.expect("jobs")
}

/// The first timed pass writes files and is kept; the next one changes
/// nothing and leaves no job.
#[tokio::test]
async fn a_timed_pass_that_changed_nothing_leaves_no_job() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    let (s, token, run) = running_scheduler(&f, &export);
    for _ in 0..2 {
        let job = export.tick(&s).await.expect("a job");
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            s.until_job_done(&job.id),
        )
        .await
        .expect("the pass ends");
    }
    let kept = jobs(&s).await;
    assert_eq!(kept.len(), 1, "only the pass that wrote files: {kept:?}");
    token.cancel();
    run.await.expect("join");
}

/// "Run now" beside timer passes that end at once: each run answers with
/// its job, never an error. A stress check only: it did not reproduce the
/// contract gate's 500 on the old code.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn run_now_answers_with_its_job_while_passes_end_at_once() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    let (s, token, run) = running_scheduler(&f, &export);
    let runner = run_now(Arc::clone(&export), Arc::clone(&s));
    for _ in 0..300 {
        let ticked = {
            let (export, s) = (Arc::clone(&export), Arc::clone(&s));
            tokio::spawn(async move { export.tick(&s).await })
        };
        let runs: Vec<_> = (0..3)
            .map(|_| tokio::spawn(runner("u-admin".to_string())))
            .collect();
        for r in runs {
            let started = r.await.expect("join").expect("run now");
            assert_eq!(started.len(), 1);
        }
        let _ = ticked.await.expect("tick");
    }
    token.cancel();
    run.await.expect("join");
}

/// A job whose pass ended cannot be promoted ("tasks: job is not active",
/// the 500 the old start-then-promote runner gave), and "Run now" after
/// that pass answers with a new job at `requested`. This does not force the
/// race itself (the old runner passes it too): the window inside one
/// `start_job` is forced in the scheduler's timed tests
/// (`a_start_whose_active_job_ends_and_is_deleted_before_the_promote_creates_a_new_job`).
#[tokio::test]
async fn run_now_after_the_pass_ended_answers_with_a_job() {
    let f = Fixture::new().await;
    let key = f.key("u-admin").await;
    let export = f.export(f.settings(&key, Files::All));
    let (s, token, run) = running_scheduler(&f, &export);
    let (job, _) = export
        .request(&s, "u-admin", Priority::Background)
        .await
        .expect("start");
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        s.until_job_done(&job.id),
    )
    .await
    .expect("the pass ends");
    assert!(matches!(
        s.promote(&job.id, Priority::Requested).await,
        Err(tasks::Error::JobInactive)
    ));
    let started = run_now(Arc::clone(&export), Arc::clone(&s))("u-admin".to_string())
        .await
        .expect("run now");
    assert_eq!(started.len(), 1);
    let (again, promoted) = &started[0];
    assert!(!promoted);
    assert_ne!(again.id, job.id);
    assert_eq!(again.priority, Priority::Requested);
    token.cancel();
    run.await.expect("join");
}
