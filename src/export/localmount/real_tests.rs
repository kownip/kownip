//! Real mounts on macOS: `mount_nfs` of the export at a folder under
//! `/tmp` (owned by this user, so no root is needed). Run with
//! `cargo test --lib export::localmount::real_tests -- --ignored --nocapture --test-threads=1`.
//!
//! The kill test runs the export in a child process (this test binary,
//! running [`child_serves_until_stdin_closes`]), kills it with `SIGKILL`
//! and starts it again on the same port and folder.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

use super::macos::{probe_blocking, MacOs, DEADTIMEOUT};
use super::{Found, MountBackend, Needs, Supervisor, Target};
use crate::export::keys::Keys;
use crate::export::nfs::{Nfs, Settings};
use crate::playback::mediabytes::Counter;
use moss_catalog::Store;
use moss_platform::config::nfs::PATH_KEY;
use moss_platform::config::SettingValue;
use moss_platform::db::Db;
use moss_platform::schedules::{MountState, MountStatus};
use moss_platform::timestamp::Timestamp;

/// The env var that makes [`child_serves_until_stdin_closes`] run: the
/// database file, port, mount folder (empty: no mount), `deadtimeout` and
/// key id, separated by tabs.
const CHILD: &str = "KOWNIP_TEST_MOUNT_CHILD";
/// The test the child runs.
const CHILD_TEST: &str = "export::localmount::real_tests::child_serves_until_stdin_closes";
/// The longest any one step may take.
const STEP: Duration = Duration::from_secs(90);

/// The files the export shows, under the library "Films".
const FILES: &[&str] = &[
    "Heat (1995)/Heat.mkv",
    "Alien (1979)/Alien.mkv",
    "Ran (1985)/Ran.mkv",
    "Up (2009)/Up.mkv",
    "Jaws (1975)/Jaws.mkv",
];

/// Unmounts its folders when dropped, whatever the test did.
struct Cleanup(Vec<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for dir in &self.0 {
            if !is_mounted(dir) {
                continue;
            }
            let plain = std::process::Command::new("/sbin/umount").arg(dir).status();
            if plain.is_ok_and(|s| s.success()) {
                continue;
            }
            let forced = std::process::Command::new("/sbin/umount")
                .arg("-f")
                .arg(dir)
                .status();
            if !forced.is_ok_and(|s| s.success()) {
                eprintln!("could not unmount {}", dir.display());
            }
        }
    }
}

fn is_mounted(dir: &Path) -> bool {
    matches!(probe_blocking(dir), Found::Kownip { .. })
}

/// A database file under `dir` with a user, the library "Films" and its
/// files on disk; returns the database and a mount key's id.
async fn catalog_in(dir: &Path) -> (Db, String) {
    let file = dir.join("moss.db");
    let db = moss_platform::db::open_sqlite(&file.to_string_lossy())
        .await
        .expect("db");
    db.migrate().await.expect("migrate");
    db.query(
        "INSERT INTO users (id, username, display_name, is_admin, created_at, updated_at) \
         VALUES ('u-admin', 'admin', 'admin', ?, 0, 0)",
    )
    .bind(true)
    .execute(&db)
    .await
    .expect("user");
    let store = Store::new(db.clone());
    let root = dir.join("films");
    let mut library = moss_catalog::Library {
        name: "Films".to_string(),
        kind: moss_catalog::KIND_MOVIES.to_string(),
        root_path: root.to_string_lossy().into_owned(),
        ..moss_catalog::Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    for rel in FILES {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(&path, rel.as_bytes()).expect("write");
        let mut movie = moss_catalog::Movie {
            library_id: library.id.clone(),
            title: rel.to_string(),
            sort_title: rel.to_string(),
            ..moss_catalog::Movie::default()
        };
        store.create_movie(&mut movie).await.expect("movie");
        let mut video = moss_catalog::VideoFile {
            owner_kind: moss_catalog::OWNER_MOVIE.to_string(),
            owner_id: movie.id.clone(),
            library_id: library.id.clone(),
            rel_path: rel.to_string(),
            size: i64::try_from(rel.len()).expect("size"),
            mtime: Timestamp(1_700_000_000_000),
            version: "v1".to_string(),
            ..moss_catalog::VideoFile::default()
        };
        store
            .save_video_file(&mut video, &mut [])
            .await
            .expect("file");
    }
    let (key, _) = Keys::new(db.clone())
        .create("mount", "u-admin", Timestamp(1_000))
        .await
        .expect("key");
    (db, key.id)
}

/// The export over `db` on `port`, mounting at `mount` with `backend`.
fn export(db: &Db, port: u16, key: &str, mount: &Path, backend: Arc<dyn MountBackend>) -> Arc<Nfs> {
    let nfs = Nfs::new(
        Arc::new(Store::new(db.clone())),
        None,
        Counter::new(None),
        None,
        Settings {
            enabled: true,
            port,
            key: key.to_string(),
            mount_path: mount.to_string_lossy().into_owned(),
        },
        moss_platform::background::Background::new(),
    );
    Arc::new(nfs.with_mount(Supervisor::new(backend)))
}

/// Waits until the mount's state passes `done`; panics after [`STEP`].
async fn wait_state(nfs: &Nfs, done: impl Fn(&MountStatus) -> bool) -> MountStatus {
    let mut changes = nfs.mount().changes();
    let waited = tokio::time::timeout(STEP, changes.wait_for(|s| done(s))).await;
    match waited {
        Ok(status) => status.expect("the mount task runs").clone(),
        Err(_) => panic!("the mount stays {:?}", nfs.mount().status()),
    }
}

/// A temporary folder under `/tmp`, canonical (`/private/tmp/..`).
fn tmp_dir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix("kownip-mount-")
        .tempdir_in("/tmp")
        .expect("dir");
    let path = std::fs::canonicalize(dir.path()).expect("dir");
    (dir, path)
}

/// `ls -R` of `dir`, bounded by `limit`: `Ok(listing)` or `Err(why)`.
async fn ls(dir: &Path, limit: Duration) -> Result<String, String> {
    let run = tokio::process::Command::new("/bin/ls")
        .arg("-R")
        .arg(dir)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(limit, run).await {
        Err(_) => Err(format!("no answer in {limit:?}")),
        Ok(Err(e)) => Err(e.to_string()),
        Ok(Ok(out)) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).into()),
        Ok(Ok(out)) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// Reads the file `rel` under the mount `dir` with `cat`, bounded by
/// `limit`: `Ok(())` when it has the bytes [`catalog_in`] wrote. Each call
/// should read a file no earlier call read: the client caches what it read,
/// and folder listings for a second, so only an unread file is sure to ask
/// the export.
async fn read(dir: &Path, rel: &str, limit: Duration) -> Result<(), String> {
    let run = tokio::process::Command::new("/bin/cat")
        .arg(dir.join("Films").join(rel))
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(limit, run).await {
        Err(_) => Err(format!("no answer in {limit:?}")),
        Ok(Err(e)) => Err(e.to_string()),
        Ok(Ok(out)) if out.status.success() && out.stdout == rel.as_bytes() => Ok(()),
        Ok(Ok(out)) if out.status.success() => Err("other bytes".to_string()),
        Ok(Ok(out)) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// Panics unless `listing` shows the export tree.
fn assert_tree(listing: &str) {
    for want in [
        "Films",
        "Heat (1995)",
        "Heat.mkv",
        "Alien (1979)",
        "Alien.mkv",
    ] {
        assert!(listing.contains(want), "ls -R has no {want}:\n{listing}");
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "mounts with mount_nfs (macOS)"]
async fn a_mount_shows_the_export_and_a_stop_unmounts_it() {
    let (_dir, base) = tmp_dir();
    let mnt = base.join("mnt");
    let _cleanup = Cleanup(vec![mnt.clone()]);
    let (db, key) = catalog_in(&base).await;
    let nfs = export(&db, free_port(), &key, &mnt, Arc::new(MacOs::default()));

    let started = Instant::now();
    nfs.apply().await;
    let status = wait_state(&nfs, |s| s.state != MountState::Mounting).await;
    assert_eq!(status.state, MountState::Mounted, "{status:?}");
    println!("mounted in {:?}", started.elapsed());
    assert!(is_mounted(&mnt));
    assert_tree(&ls(&mnt, STEP).await.expect("ls"));

    nfs.close().await;
    assert!(!is_mounted(&mnt), "close left the mount");
    assert_eq!(nfs.mount().status().state, MountState::Off);
    let left = std::fs::read_dir(&mnt).expect("folder").count();
    assert_eq!(left, 0, "the folder has files after the unmount");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "mounts with mount_nfs (macOS)"]
async fn a_new_folder_moves_the_mount() {
    let (_dir, base) = tmp_dir();
    let (a, b) = (base.join("a"), base.join("b"));
    let _cleanup = Cleanup(vec![a.clone(), b.clone()]);
    let (db, key) = catalog_in(&base).await;
    let nfs = export(&db, free_port(), &key, &a, Arc::new(MacOs::default()));
    nfs.apply().await;
    let status = wait_state(&nfs, |s| s.state != MountState::Mounting).await;
    assert_eq!(status.state, MountState::Mounted, "{status:?}");
    assert_tree(&ls(&a, STEP).await.expect("ls a"));

    let b_text = b.to_string_lossy().into_owned();
    nfs.set_setting(PATH_KEY, &SettingValue::Text(b_text.clone()));
    nfs.apply().await;
    // `apply` returns once the old folder is unmounted.
    assert!(!is_mounted(&a), "the old folder is still mounted");
    let status = wait_state(&nfs, |s| {
        s.state != MountState::Mounting && s.path.as_deref() == Some(b_text.as_str())
    })
    .await;
    assert_eq!(status.state, MountState::Mounted, "{status:?}");
    assert_tree(&ls(&b, STEP).await.expect("ls b"));
    assert_eq!(std::fs::read_dir(&a).expect("a").count(), 0);

    nfs.close().await;
    assert!(!is_mounted(&b));
}

/// A backend that prints each call for the parent test to read.
struct Logged(MacOs);

#[async_trait]
impl MountBackend for Logged {
    fn unsupported(&self) -> Option<String> {
        self.0.unsupported()
    }

    fn needs(&self) -> Needs {
        self.0.needs()
    }

    fn unmount_advice(&self) -> &'static str {
        self.0.unmount_advice()
    }

    async fn probe(&self, path: &Path) -> Found {
        let found = self.0.probe(path).await;
        println!("CALL probe {found:?}");
        found
    }

    async fn mount(&self, target: &Target) -> Result<(), String> {
        let out = self.0.mount(target).await;
        println!("CALL mount {out:?}");
        out
    }

    async fn unmount(&self, path: &Path, force: bool) -> Result<(), String> {
        let out = self.0.unmount(path, force).await;
        println!("CALL unmount force={force} {out:?}");
        out
    }

    async fn check(&self, target: &Target) -> Result<(), String> {
        let out = self.0.check(target).await;
        println!("CALL check {out:?}");
        out
    }
}

/// The export in a child process, for the kill test: runs only with
/// [`CHILD`] set. Prints `READY <state>` once it listens (and, with a
/// folder, once the mount settled), then serves until its stdin closes and
/// stops gracefully.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "the kill test's child process"]
async fn child_serves_until_stdin_closes() {
    let Ok(spec) = std::env::var(CHILD) else {
        println!("{CHILD} is not set; this test runs as the kill test's child");
        return;
    };
    let fields: Vec<&str> = spec.split('\t').collect();
    let [db, port, mnt, deadtimeout, key] = fields[..] else {
        panic!("{CHILD} has {} fields", fields.len());
    };
    let db = moss_platform::db::open_sqlite(db).await.expect("db");
    let port: u16 = port.parse().expect("port");
    let deadtimeout: u32 = deadtimeout.parse().expect("deadtimeout");
    let backend = Arc::new(Logged(MacOs::with_deadtimeout(deadtimeout)));
    let nfs = export(&db, port, key, Path::new(mnt), backend);
    nfs.apply().await;
    assert!(nfs.status().listening, "{:?}", nfs.status());
    let state = if mnt.is_empty() {
        MountState::Off
    } else {
        wait_state(&nfs, |s| s.state != MountState::Mounting)
            .await
            .state
    };
    println!("READY {state:?}");
    // Serve until the parent closes stdin (or is gone).
    let _ = tokio::task::spawn_blocking(|| {
        use std::io::Read;
        let mut rest = Vec::new();
        std::io::stdin().read_to_end(&mut rest)
    })
    .await;
    nfs.close().await;
    println!("CLOSED");
}

/// A running child: its stdout lines arrive on `lines`.
struct Child {
    process: tokio::process::Child,
    lines: mpsc::UnboundedReceiver<String>,
}

impl Child {
    /// Starts the child with `spec` (see [`CHILD`]).
    fn start(spec: &str) -> Child {
        let exe = std::env::current_exe().expect("test binary");
        let mut process = tokio::process::Command::new(exe)
            .args([
                CHILD_TEST,
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, spec)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn the child");
        let stdout = process.stdout.take().expect("stdout");
        let (tx, lines) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Child { process, lines }
    }

    /// Waits for `READY`; returns its state and the calls before it.
    async fn ready(&mut self) -> (String, Vec<String>) {
        let mut calls = Vec::new();
        let lines = &mut self.lines;
        let wait = async {
            while let Some(line) = lines.recv().await {
                println!("  child: {line}");
                // The test harness prints its "test .. ... " before the
                // child's first line, on the same line.
                if let Some((_, state)) = line.split_once("READY ") {
                    return state.to_string();
                }
                if let Some((_, call)) = line.split_once("CALL ") {
                    calls.push(call.to_string());
                }
            }
            panic!("the child ended before READY");
        };
        let state = tokio::time::timeout(STEP, wait)
            .await
            .expect("the child is ready in time");
        (state, calls)
    }

    /// `SIGKILL`, and waits for the process to end.
    async fn kill(mut self) {
        self.process.kill().await.expect("kill");
    }

    /// Closes stdin (a graceful stop) and waits for the process to end.
    async fn stop(mut self) {
        drop(self.process.stdin.take());
        let status = tokio::time::timeout(STEP, self.process.wait())
            .await
            .expect("the child stops in time")
            .expect("wait");
        assert!(status.success(), "the child failed: {status}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "mounts with mount_nfs (macOS) and kills a child process"]
async fn a_killed_export_is_mounted_again_on_restart() {
    let (_dir, base) = tmp_dir();
    let mnt = base.join("mnt");
    let _cleanup = Cleanup(vec![mnt.clone()]);
    let (db, key) = catalog_in(&base).await;
    db.close().await;
    let port = free_port();
    let file = base.join("moss.db").to_string_lossy().into_owned();
    let spec = |mount: &Path| {
        let mount = mount.to_string_lossy();
        format!("{file}\t{port}\t{mount}\t{DEADTIMEOUT}\t{key}")
    };

    // 1. Mounted, then killed: the mount stays, nothing serves it.
    let mut first = Child::start(&spec(&mnt));
    let (state, _) = first.ready().await;
    assert_eq!(state, "Mounted");
    assert_tree(&ls(&mnt, STEP).await.expect("ls"));
    first.kill().await;
    assert!(is_mounted(&mnt), "the mount went with the process");
    let dead = Instant::now();
    let while_dead = read(&mnt, FILES[1], Duration::from_secs(5)).await;
    println!(
        "read while the export is down ({:?}): {while_dead:?}",
        dead.elapsed()
    );
    assert!(while_dead.is_err(), "a read answered with nothing serving");

    // 2. Restarted with the mount: the supervisor finds the old mount.
    let restarted = Instant::now();
    let mut second = Child::start(&spec(&mnt));
    let (state, calls) = second.ready().await;
    let to_ready = restarted.elapsed();
    let readable = read(&mnt, FILES[2], STEP).await;
    let to_read = restarted.elapsed();
    println!("restart with the mount: calls {calls:?}");
    println!("restart with the mount: ready {to_ready:?}, read {to_read:?}");
    assert_eq!(state, "Mounted");
    readable.expect("a read after the restart");
    assert_tree(&ls(&mnt, STEP).await.expect("ls after the restart"));
    let how = if calls.iter().any(|c| c.starts_with("mount")) {
        "force-unmounted and mounted again"
    } else {
        "the old mount answered and was kept"
    };
    println!("restart with the mount: {how}");
    second.stop().await;
    assert!(!is_mounted(&mnt), "a graceful stop left the mount");

    // 3. Killed again, then restarted without the mount: does the soft
    // mount answer again by itself once the export is back?
    let mut third = Child::start(&spec(&mnt));
    assert_eq!(third.ready().await.0, "Mounted");
    read(&mnt, FILES[3], STEP)
        .await
        .expect("a read on the third mount");
    third.kill().await;
    let restarted = Instant::now();
    let mut listener = Child::start(&spec(Path::new("")));
    listener.ready().await;
    let to_listen = restarted.elapsed();
    let readable = read(&mnt, FILES[4], STEP).await;
    let to_read = restarted.elapsed();
    println!("export only: listening {to_listen:?}, read {to_read:?}: {readable:?}");
    readable.expect("the soft mount answers again by itself");
    listener.stop().await;
    // The cleanup guard unmounts the mount the third child left.
}
