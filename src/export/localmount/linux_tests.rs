//! Real FUSE mounts on Linux, at a folder under `/tmp`. They need
//! `/dev/fuse` and the right to mount (root, or `fusermount3`); in a
//! container, `--device /dev/fuse --cap-add SYS_ADMIN` (and
//! `--security-opt apparmor:unconfined` where AppArmor runs). Run with
//! `cargo test --features fuse --lib export::localmount::linux_tests -- --ignored --nocapture --test-threads=1`.
//!
//! The kill test runs moss's mount in a child process (this test binary,
//! running [`child_serves_until_stdin_closes`]), kills it with `SIGKILL`
//! and starts it again on the same folder.

use std::io::ErrorKind;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

use super::linux::Linux;
use super::{mountinfo, Found, MountBackend, Needs, Supervisor, Target};
use crate::export::keys::Keys;
use crate::export::nfs::{Nfs, Settings};
use crate::playback::mediabytes::Counter;
use moss_catalog::Store;
use moss_platform::db::Db;
use moss_platform::schedules::{MountState, MountStatus};
use moss_platform::timestamp::Timestamp;

/// The env var that makes [`child_serves_until_stdin_closes`] run: the
/// database file, the mount folder and the key id, separated by tabs.
const CHILD: &str = "KOWNIP_TEST_MOUNT_CHILD";
/// The test the child runs.
const CHILD_TEST: &str = "export::localmount::linux_tests::child_serves_until_stdin_closes";
/// The longest any one step may take.
const STEP: Duration = Duration::from_secs(90);

/// The small files the mount shows, under the library "Films"; each holds
/// its own path.
const FILES: &[&str] = &[
    "Heat (1995)/Heat.mkv",
    "Alien (1979)/Alien.mkv",
    "Ran (1985)/Ran.mkv",
    "Up (2009)/Up.mkv",
];
/// A large file under "Films", holding [`pattern`] of [`BIG`] bytes.
const BIG_FILE: &str = "Big (2000)/Big.mkv";
/// Its size: 24 MiB and a bit, so the last read is short.
const BIG: usize = (24 << 20) + 12_345;
/// The read size of the random reads.
const MIB: usize = 1 << 20;

/// `len` bytes that differ at every offset in a way a wrong offset shows.
fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 ^ (i as u8))
        .collect()
}

/// Unmounts its folders (lazily) when dropped, whatever the test did.
struct Cleanup(Vec<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for dir in &self.0 {
            if !is_mounted(dir) {
                continue;
            }
            let done = if rustix::process::geteuid().is_root() {
                rustix::mount::unmount(dir, rustix::mount::UnmountFlags::DETACH).is_ok()
            } else {
                std::process::Command::new("fusermount3")
                    .args(["-u", "-z"])
                    .arg(dir)
                    .status()
                    .is_ok_and(|s| s.success())
            };
            if !done {
                eprintln!("could not unmount {}", dir.display());
            }
        }
    }
}

fn is_mounted(dir: &Path) -> bool {
    let table = std::fs::read_to_string("/proc/self/mountinfo").expect("mountinfo");
    matches!(mountinfo::found(&table, dir), Found::Kownip { .. })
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
    let big = pattern(BIG);
    let files = FILES
        .iter()
        .map(|rel| (*rel, rel.as_bytes()))
        .chain([(BIG_FILE, big.as_slice())]);
    for (rel, bytes) in files {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(&path, bytes).expect("write");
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
            size: i64::try_from(bytes.len()).expect("size"),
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

/// moss's export service over `db` with the NFS export off, mounting at
/// `mount` over FUSE; `logged` prints each backend call.
fn export(db: &Db, key: &str, mount: &Path, logged: bool) -> Arc<Nfs> {
    let nfs = Nfs::new(
        Arc::new(Store::new(db.clone())),
        None,
        Counter::new(None),
        None,
        Settings {
            enabled: false,
            port: 0,
            key: key.to_string(),
            mount_path: mount.to_string_lossy().into_owned(),
        },
        moss_platform::background::Background::new(),
    );
    if !logged {
        return Arc::new(nfs);
    }
    let backend = Arc::new(Logged(Linux::new(Arc::clone(nfs.shared()))));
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

/// A temporary folder under `/tmp`, canonical.
fn tmp_dir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix("kownip-mount-")
        .tempdir_in("/tmp")
        .expect("dir");
    let path = std::fs::canonicalize(dir.path()).expect("dir");
    (dir, path)
}

/// Runs `f` on a blocking thread, bounded by `limit`.
async fn bounded<T: Send + 'static>(
    limit: Duration,
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    match tokio::time::timeout(limit, tokio::task::spawn_blocking(f)).await {
        Err(_) => Err(std::io::Error::new(
            ErrorKind::TimedOut,
            format!("no answer in {limit:?}"),
        )),
        Ok(joined) => joined.expect("the blocking call"),
    }
}

/// Every path under `dir`, relative, sorted.
async fn walk(dir: &Path) -> std::io::Result<Vec<String>> {
    let dir = dir.to_path_buf();
    bounded(STEP, move || {
        let mut out = Vec::new();
        let mut stack = vec![dir.clone()];
        while let Some(at) = stack.pop() {
            for entry in std::fs::read_dir(&at)? {
                let path = entry?.path();
                let rel = path.strip_prefix(&dir).expect("under dir");
                out.push(rel.to_string_lossy().into_owned());
                if path.is_dir() {
                    stack.push(path);
                }
            }
        }
        out.sort();
        Ok(out)
    })
    .await
}

/// The bytes of the file `rel` under "Films" in the mount `dir`.
async fn read(dir: &Path, rel: &str, limit: Duration) -> std::io::Result<Vec<u8>> {
    let path = dir.join("Films").join(rel);
    bounded(limit, move || std::fs::read(path)).await
}

/// Panics unless `paths` (from [`walk`]) are the library's tree.
fn assert_tree(paths: &[String]) {
    for want in FILES.iter().chain([&BIG_FILE]) {
        let path = format!("Films/{want}");
        assert!(paths.contains(&path), "the mount has no {path}: {paths:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "mounts over FUSE (Linux)"]
async fn a_mount_shows_the_library_and_a_stop_unmounts_it() {
    let (_dir, base) = tmp_dir();
    let mnt = base.join("mnt");
    let _cleanup = Cleanup(vec![mnt.clone()]);
    let (db, key) = catalog_in(&base).await;
    let nfs = export(&db, &key, &mnt, false);

    let started = Instant::now();
    nfs.apply().await;
    let status = wait_state(&nfs, |s| s.state != MountState::Mounting).await;
    assert_eq!(status.state, MountState::Mounted, "{status:?}");
    println!("mounted in {:?} ({:?})", started.elapsed(), status.note);
    assert!(is_mounted(&mnt));
    assert!(!nfs.status().listening, "the NFS export stays off");
    assert_tree(&walk(&mnt).await.expect("walk"));
    for rel in FILES {
        let bytes = read(&mnt, rel, STEP).await.expect(rel);
        assert_eq!(bytes, rel.as_bytes(), "{rel}");
    }

    // Read-only: every change is refused.
    let films = mnt.join("Films");
    let heat = films.join(FILES[0]);
    let changes = bounded(STEP, move || {
        Ok([
            std::fs::OpenOptions::new()
                .write(true)
                .open(&heat)
                .map(|_| ()),
            std::fs::write(films.join("new.mkv"), b"x"),
            std::fs::create_dir(films.join("new")),
            std::fs::remove_file(&heat),
            std::fs::rename(&heat, films.join("moved.mkv")),
        ])
    })
    .await
    .expect("changes");
    for change in changes {
        let error = change.expect_err("a change is refused");
        assert_eq!(error.raw_os_error(), Some(libc_erofs()), "{error}");
    }

    nfs.close().await;
    assert!(!is_mounted(&mnt), "close left the mount");
    assert_eq!(nfs.mount().status().state, MountState::Off);
    let left = std::fs::read_dir(&mnt).expect("folder").count();
    assert_eq!(left, 0, "the folder has files after the unmount");
}

/// `EROFS`.
fn libc_erofs() -> i32 {
    rustix::io::Errno::ROFS.raw_os_error()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "mounts over FUSE (Linux)"]
async fn random_mib_reads_have_the_bytes_of_the_file() {
    let (_dir, base) = tmp_dir();
    let mnt = base.join("mnt");
    let _cleanup = Cleanup(vec![mnt.clone()]);
    let (db, key) = catalog_in(&base).await;
    let nfs = export(&db, &key, &mnt, false);
    nfs.apply().await;
    let status = wait_state(&nfs, |s| s.state != MountState::Mounting).await;
    assert_eq!(status.state, MountState::Mounted, "{status:?}");

    let path = mnt.join("Films").join(BIG_FILE);
    let summary = bounded(STEP, move || {
        let want = pattern(BIG);
        let file = std::fs::File::open(&path)?;
        assert_eq!(file.metadata()?.len(), BIG as u64);
        // Random 1 MiB reads, from 4 threads at once.
        let started = Instant::now();
        let threads: Vec<_> = (0..4u64)
            .map(|t| {
                let file = file.try_clone().expect("clone");
                let want = want.clone();
                std::thread::spawn(move || -> std::io::Result<u64> {
                    let mut seed = 0x9e37_79b9_7f4a_7c15u64 ^ t;
                    let mut buf = vec![0u8; MIB];
                    let mut read = 0u64;
                    for _ in 0..64 {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        let offset = (seed % BIG as u64) as usize;
                        let end = (offset + MIB).min(BIG);
                        let got = &mut buf[..end - offset];
                        file.read_exact_at(got, offset as u64)?;
                        assert!(got == &want[offset..end], "1 MiB at {offset} differs");
                        read += got.len() as u64;
                    }
                    Ok(read)
                })
            })
            .collect();
        let mut random = 0;
        for thread in threads {
            random += thread.join().expect("reader")?;
        }
        let random_time = started.elapsed();
        // The whole file, in order.
        let started = Instant::now();
        let all = std::fs::read(mnt.join("Films").join(BIG_FILE))?;
        let sequential_time = started.elapsed();
        assert!(all == want, "the whole file differs");
        Ok(format!(
            "random: {random} bytes in {random_time:?} ({:.0} MiB/s); \
             sequential: {} bytes in {sequential_time:?} ({:.0} MiB/s)",
            random as f64 / MIB as f64 / random_time.as_secs_f64(),
            all.len(),
            all.len() as f64 / MIB as f64 / sequential_time.as_secs_f64(),
        ))
    })
    .await
    .expect("the reads (no ENOTCONN)");
    println!("{summary}");
    nfs.close().await;
    assert!(!is_mounted(&base.join("mnt")));
}

/// A backend that prints each call for the parent test to read.
struct Logged(Linux);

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

    fn note(&self) -> Option<String> {
        self.0.note()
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

/// The mount in a child process, for the kill test: runs only with
/// [`CHILD`] set. Prints `READY <state>` once the mount settled, then
/// serves until its stdin closes and stops gracefully.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "the kill test's child process"]
async fn child_serves_until_stdin_closes() {
    let Ok(spec) = std::env::var(CHILD) else {
        println!("{CHILD} is not set; this test runs as the kill test's child");
        return;
    };
    let fields: Vec<&str> = spec.split('\t').collect();
    let [db, mnt, key] = fields[..] else {
        panic!("{CHILD} has {} fields", fields.len());
    };
    let db = moss_platform::db::open_sqlite(db).await.expect("db");
    let nfs = export(&db, key, Path::new(mnt), true);
    nfs.apply().await;
    let state = wait_state(&nfs, |s| s.state != MountState::Mounting)
        .await
        .state;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "mounts over FUSE (Linux) and kills a child process"]
async fn a_killed_moss_is_mounted_again_on_restart() {
    let (_dir, base) = tmp_dir();
    let mnt = base.join("mnt");
    let _cleanup = Cleanup(vec![mnt.clone()]);
    let (db, key) = catalog_in(&base).await;
    db.close().await;
    let file = base.join("moss.db").to_string_lossy().into_owned();
    let spec = format!("{file}\t{}\t{key}", mnt.to_string_lossy());

    // 1. Mounted, then killed: the mount stays, and answers ENOTCONN.
    let mut first = Child::start(&spec);
    let (state, _) = first.ready().await;
    assert_eq!(state, "Mounted");
    assert_tree(&walk(&mnt).await.expect("walk"));
    first.kill().await;
    assert!(is_mounted(&mnt), "the mount went with the process");
    let while_dead = read(&mnt, FILES[1], Duration::from_secs(5)).await;
    println!("read while moss is down: {while_dead:?}");
    let error = while_dead.expect_err("a read answered with nothing serving");
    assert_eq!(
        error.raw_os_error(),
        Some(rustix::io::Errno::NOTCONN.raw_os_error()),
        "{error}"
    );

    // 2. Restarted: the supervisor finds the dead mount, clears it and
    // mounts again, with no step by hand.
    let restarted = Instant::now();
    let mut second = Child::start(&spec);
    let (state, calls) = second.ready().await;
    let to_ready = restarted.elapsed();
    let readable = read(&mnt, FILES[2], STEP).await;
    let to_read = restarted.elapsed();
    println!("restart: calls {calls:?}");
    println!("restart: ready {to_ready:?}, read {to_read:?}");
    assert_eq!(state, "Mounted");
    assert_eq!(
        readable.expect("a read after the restart"),
        FILES[2].as_bytes()
    );
    assert!(
        calls.iter().any(|c| c.starts_with("unmount force=true Ok")),
        "the dead mount was not cleared: {calls:?}"
    );
    assert!(
        calls.iter().any(|c| c.starts_with("mount Ok")),
        "not mounted again: {calls:?}"
    );
    assert_tree(&walk(&mnt).await.expect("walk after the restart"));

    // 3. A graceful stop unmounts and leaves an empty folder.
    second.stop().await;
    assert!(!is_mounted(&mnt), "a graceful stop left the mount");
    assert_eq!(std::fs::read_dir(&mnt).expect("folder").count(), 0);
}
