//! The supervisor over a fake backend with paused time, and the checks of a
//! mount folder.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::time::Instant;

use super::*;

/// What runs on each call of a [`Fake`].
type OnCall = Box<dyn Fn(&str) + Send>;

/// A mount table in memory. Every call is recorded with its time since the
/// fake was made.
pub(crate) struct Fake {
    start: Instant,
    calls: Mutex<Vec<(Duration, String)>>,
    /// Folders this fake mounted (or found mounted) that answer.
    mounted: Mutex<Vec<PathBuf>>,
    /// Other entries of the table: stale mounts, other file systems.
    table: Mutex<HashMap<PathBuf, Found>>,
    /// The errors of the next mount calls; empty: a mount succeeds.
    mount_errors: Mutex<VecDeque<String>>,
    /// Whether the mounts stopped answering (the server died); an unmount
    /// clears it.
    dead: Mutex<bool>,
    /// Runs on each call, with the call (tests look at the world then).
    on_call: Mutex<Option<OnCall>>,
    /// What this fake says it needs: by default what macOS needs.
    needs: Mutex<Needs>,
    /// The note of a working mount.
    note: Mutex<Option<String>>,
}

/// What the macOS backend needs (the NFS export, a key, an own folder).
pub(crate) const NFS_NEEDS: Needs = Needs {
    export: true,
    key: true,
    own_folder: true,
};

/// What a FUSE backend needs when moss does not run as root.
pub(crate) const FUSE_NEEDS: Needs = Needs {
    export: false,
    key: true,
    own_folder: true,
};

impl Fake {
    pub(crate) fn new() -> Arc<Fake> {
        Arc::new(Fake {
            start: Instant::now(),
            calls: Mutex::new(Vec::new()),
            mounted: Mutex::new(Vec::new()),
            table: Mutex::new(HashMap::new()),
            mount_errors: Mutex::new(VecDeque::new()),
            dead: Mutex::new(false),
            on_call: Mutex::new(None),
            needs: Mutex::new(NFS_NEEDS),
            note: Mutex::new(None),
        })
    }

    /// A fake that needs `needs`.
    pub(crate) fn needing(needs: Needs) -> Arc<Fake> {
        let fake = Fake::new();
        *fake.needs.lock().unwrap() = needs;
        fake
    }

    fn set_note(&self, note: &str) {
        *self.note.lock().unwrap() = Some(note.to_string());
    }

    fn record(&self, call: String) {
        if let Some(f) = self.on_call.lock().unwrap().as_ref() {
            f(&call);
        }
        self.calls
            .lock()
            .unwrap()
            .push((self.start.elapsed(), call));
    }

    /// The calls so far, without their times.
    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, c)| c.clone())
            .collect()
    }

    /// The whole seconds since the start of each call that starts with
    /// `prefix`.
    fn times(&self, prefix: &str) -> Vec<u64> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, c)| c.starts_with(prefix))
            .map(|(t, _)| t.as_secs())
            .collect()
    }

    pub(crate) fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }

    /// Runs `f` on each later call, with the call.
    pub(crate) fn on_call(&self, f: impl Fn(&str) + Send + 'static) {
        *self.on_call.lock().unwrap() = Some(Box::new(f));
    }

    fn set_found(&self, path: &Path, found: Found) {
        self.table.lock().unwrap().insert(path.to_path_buf(), found);
    }

    fn set_mounted(&self, path: &Path) {
        self.mounted.lock().unwrap().push(path.to_path_buf());
    }

    pub(crate) fn is_mounted(&self, path: &Path) -> bool {
        self.mounted.lock().unwrap().iter().any(|p| p == path)
    }

    fn fail_mounts(&self, errors: &[&str]) {
        self.mount_errors
            .lock()
            .unwrap()
            .extend(errors.iter().map(|e| e.to_string()));
    }

    fn kill(&self) {
        *self.dead.lock().unwrap() = true;
    }
}

#[async_trait]
impl MountBackend for Fake {
    fn unsupported(&self) -> Option<String> {
        None
    }

    fn needs(&self) -> Needs {
        *self.needs.lock().unwrap()
    }

    fn unmount_advice(&self) -> &'static str {
        "unmount it (fake -u) and try again"
    }

    fn note(&self) -> Option<String> {
        self.note.lock().unwrap().clone()
    }

    async fn probe(&self, path: &Path) -> Found {
        self.record(format!("probe {}", path.display()));
        if self.is_mounted(path) {
            return Found::Kownip { owner: our_uid() };
        }
        self.table
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .unwrap_or(Found::Nothing)
    }

    async fn mount(&self, target: &Target) -> Result<(), String> {
        match target.port {
            Some(port) => self.record(format!("mount {} {port}", target.path.display())),
            None => self.record(format!("mount {}", target.path.display())),
        }
        if let Some(error) = self.mount_errors.lock().unwrap().pop_front() {
            return Err(error);
        }
        self.mounted.lock().unwrap().push(target.path.clone());
        Ok(())
    }

    async fn unmount(&self, path: &Path, force: bool) -> Result<(), String> {
        let flag = if force { "-f " } else { "" };
        self.record(format!("unmount {flag}{}", path.display()));
        self.mounted.lock().unwrap().retain(|p| p != path);
        self.table.lock().unwrap().remove(path);
        *self.dead.lock().unwrap() = false;
        Ok(())
    }

    async fn check(&self, target: &Target) -> Result<(), String> {
        self.record(format!("check {}", target.path.display()));
        if !self.is_mounted(&target.path) {
            return Err("not mounted".to_string());
        }
        if *self.dead.lock().unwrap() {
            return Err("stale".to_string());
        }
        Ok(())
    }
}

/// Lets the loop run until it waits (the fake answers at once).
pub(crate) async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    a: PathBuf,
    b: PathBuf,
    fake: Arc<Fake>,
    sup: Supervisor,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().expect("tempdir");
    let base = std::fs::canonicalize(dir.path()).expect("canonical");
    let fake = Fake::new();
    let sup = Supervisor::new(Arc::clone(&fake) as Arc<dyn MountBackend>);
    Setup {
        a: base.join("a"),
        b: base.join("b"),
        _dir: dir,
        fake,
        sup,
    }
}

fn target(path: &Path) -> Option<Target> {
    Some(Target {
        path: path.to_path_buf(),
        port: Some(4000),
    })
}

fn at(path: &Path, call: &str) -> String {
    format!("{call} {}", path.display())
}

#[tokio::test(start_paused = true)]
async fn start_cleans_a_stale_mount_then_mounts() {
    let s = setup();
    s.fake.set_found(&s.a, Found::Kownip { owner: our_uid() });
    s.sup.set(target(&s.a)).await;
    settle().await;
    assert_eq!(
        s.fake.calls(),
        vec![
            at(&s.a, "probe"),
            at(&s.a, "check"),
            at(&s.a, "unmount -f"),
            format!("mount {} 4000", s.a.display()),
        ]
    );
    let status = s.sup.status();
    assert_eq!(status.state, MountState::Mounted);
    assert_eq!(status.path.as_deref(), Some(s.a.to_str().unwrap()));
    assert!(s.a.is_dir(), "the folder is created");
}

#[tokio::test(start_paused = true)]
async fn start_keeps_a_mount_that_answers() {
    let s = setup();
    s.fake.set_mounted(&s.a);
    s.sup.set(target(&s.a)).await;
    settle().await;
    assert_eq!(s.fake.calls(), vec![at(&s.a, "probe"), at(&s.a, "check")]);
    assert_eq!(s.sup.status().state, MountState::Mounted);
}

#[tokio::test(start_paused = true)]
async fn start_unmounts_a_mount_that_does_not_answer() {
    let s = setup();
    s.fake
        .set_found(&s.a, Found::Unanswered("timed out".into()));
    s.sup.set(target(&s.a)).await;
    settle().await;
    assert_eq!(
        s.fake.calls(),
        vec![
            at(&s.a, "probe"),
            at(&s.a, "unmount -f"),
            format!("mount {} 4000", s.a.display()),
        ]
    );
    assert_eq!(s.sup.status().state, MountState::Mounted);
}

#[tokio::test(start_paused = true)]
async fn stop_unmounts_before_set_returns() {
    let s = setup();
    s.sup.set(target(&s.a)).await;
    settle().await;
    s.fake.clear();
    s.sup.set(None).await;
    assert_eq!(s.fake.calls(), vec![at(&s.a, "unmount")]);
    let status = s.sup.status();
    assert_eq!(status.state, MountState::Off);
    assert_eq!(status.path, None);
    assert!(!s.fake.is_mounted(&s.a));
    // Nothing runs once off.
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert_eq!(s.fake.calls(), vec![at(&s.a, "unmount")]);
}

#[tokio::test(start_paused = true)]
async fn a_path_change_unmounts_the_old_folder_and_mounts_the_new() {
    let s = setup();
    s.sup.set(target(&s.a)).await;
    settle().await;
    s.fake.clear();
    s.sup.set(target(&s.b)).await;
    // `set` returns once the old folder is unmounted; the new mount may
    // already have run after that.
    assert_eq!(s.fake.calls().first(), Some(&at(&s.a, "unmount")));
    assert!(!s.fake.is_mounted(&s.a));
    settle().await;
    assert_eq!(
        s.fake.calls(),
        vec![
            at(&s.a, "unmount"),
            at(&s.b, "probe"),
            format!("mount {} 4000", s.b.display()),
        ]
    );
    assert!(s.fake.is_mounted(&s.b) && !s.fake.is_mounted(&s.a));
    assert_eq!(s.sup.status().path.as_deref(), Some(s.b.to_str().unwrap()));
    // The same target again changes nothing.
    s.fake.clear();
    s.sup.set(target(&s.b)).await;
    settle().await;
    assert!(s.fake.calls().is_empty(), "{:?}", s.fake.calls());
}

#[tokio::test(start_paused = true)]
async fn a_port_change_remounts() {
    let s = setup();
    s.sup.set(target(&s.a)).await;
    settle().await;
    s.fake.clear();
    s.sup
        .set(Some(Target {
            path: s.a.clone(),
            port: Some(4001),
        }))
        .await;
    settle().await;
    assert_eq!(
        s.fake.calls(),
        vec![
            at(&s.a, "unmount"),
            at(&s.a, "probe"),
            format!("mount {} 4001", s.a.display()),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_failed_check_force_unmounts_and_remounts_with_backoff() {
    let s = setup();
    s.sup.set(target(&s.a)).await;
    settle().await;
    // Checks every 10 s while the mount answers.
    tokio::time::sleep(Duration::from_secs(35)).await;
    assert_eq!(s.fake.times("check"), vec![10, 20, 30]);

    // The export dies at 35 s; the check at 40 s finds it; the mount then
    // fails four times before it works.
    s.fake.kill();
    s.fake
        .fail_mounts(&["refused", "refused", "refused", "refused"]);
    tokio::time::sleep(Duration::from_millis(5_500)).await;
    assert_eq!(s.fake.times("unmount -f"), vec![40]);
    let status = s.sup.status();
    assert_eq!(status.state, MountState::Error);
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|e| e.contains("does not answer")),
        "{status:?}"
    );
    tokio::time::sleep(Duration::from_secs(60)).await;
    // Tries 1, 2, 4, 8 and 16 s apart; the last one mounts.
    assert_eq!(s.fake.times("mount"), vec![0, 41, 43, 47, 55, 71]);
    let status = s.sup.status();
    assert_eq!(status.state, MountState::Mounted);
    assert_eq!(status.error, None);
    assert!(
        status
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("refused")),
        "{status:?}"
    );

    // The checks that passed reset the backoff: the next failure retries
    // after 1 s.
    s.fake.clear();
    s.fake.kill();
    s.fake.fail_mounts(&["refused"]);
    tokio::time::sleep(Duration::from_secs(30)).await;
    let fail = s.fake.times("check")[0];
    assert_eq!(s.fake.times("unmount -f"), vec![fail]);
    assert_eq!(s.fake.times("mount"), vec![fail + 1, fail + 3]);
    assert_eq!(s.sup.status().state, MountState::Mounted);
}

#[tokio::test(start_paused = true)]
async fn the_backoff_stops_at_a_minute() {
    let s = setup();
    s.fake.fail_mounts(&["refused"; 12]);
    s.sup.set(target(&s.a)).await;
    tokio::time::sleep(Duration::from_secs(600)).await;
    let times = s.fake.times("mount");
    let gaps: Vec<u64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    assert_eq!(gaps, vec![1, 2, 4, 8, 16, 32, 60, 60, 60, 60, 60, 60]);
}

/// What `run` logs on this thread, as text.
fn logged(run: impl FnOnce()) -> String {
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
        type Writer = Capture;
        fn make_writer(&'a self) -> Capture {
            self.clone()
        }
    }
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    {
        let _guard = crate::platform::testlog::capture(subscriber);
        run();
    }
    let bytes = capture.0.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn each_state_change_is_logged_once() {
    let log = logged(|| {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap();
        rt.block_on(async {
            let s = setup();
            s.fake.fail_mounts(&["refused"; 6]);
            s.sup.set(target(&s.a)).await;
            tokio::time::sleep(Duration::from_secs(300)).await;
            assert_eq!(s.fake.times("mount").len(), 7);
            assert_eq!(s.sup.status().state, MountState::Mounted);
            s.sup.set(None).await;
        });
    });
    let count = |what: &str| log.lines().filter(|l| l.contains(what)).count();
    assert_eq!(count("mount: mounting"), 1, "{log}");
    assert_eq!(count("mount: not mounted"), 1, "{log}");
    assert_eq!(count("mount: mounted"), 1, "{log}");
    assert_eq!(count("mount: off"), 1, "{log}");
}

#[tokio::test(start_paused = true)]
async fn something_else_mounted_is_an_error_and_is_left_alone() {
    let s = setup();
    s.fake
        .set_found(&s.a, Found::Other("smbfs from //nas/share".into()));
    s.sup.set(target(&s.a)).await;
    settle().await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    let calls = s.fake.calls();
    assert!(calls.iter().all(|c| c.starts_with("probe")), "{calls:?}");
    let status = s.sup.status();
    assert_eq!(status.state, MountState::Error);
    assert!(status.error.unwrap().contains("smbfs"));
}

#[tokio::test(start_paused = true)]
async fn a_folder_with_files_is_not_mounted_over() {
    let s = setup();
    std::fs::create_dir_all(&s.a).unwrap();
    std::fs::write(s.a.join("keep.txt"), b"x").unwrap();
    s.sup.set(target(&s.a)).await;
    settle().await;
    assert!(!s.fake.calls().iter().any(|c| c.starts_with("mount")));
    let status = s.sup.status();
    assert_eq!(status.state, MountState::Error);
    assert_eq!(status.error.as_deref(), Some(NOT_EMPTY));
}

#[tokio::test(start_paused = true)]
async fn an_unsupported_platform_reports_it_and_does_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mnt");
    for why in [UNSUPPORTED, NO_FUSE] {
        let sup = Supervisor::new(Arc::new(Unsupported(why)));
        sup.set(target(&path)).await;
        settle().await;
        let status = sup.status();
        assert_eq!(status.state, MountState::Unsupported);
        assert_eq!(status.error.as_deref(), Some(why));
        assert!(!path.exists(), "nothing is created");
        sup.set(None).await;
        assert_eq!(sup.status().state, MountState::Off);
    }
    assert!(NO_FUSE.contains("`fuse` feature"), "{NO_FUSE}");
    // Nothing to wait for: a set folder shows the reason at once.
    let needs = Unsupported(NO_FUSE).needs();
    assert!(!needs.export && !needs.key && !needs.own_folder);
}

#[tokio::test(start_paused = true)]
async fn a_mount_without_a_port_mounts_the_folder() {
    let s = setup();
    s.sup
        .set(Some(Target {
            path: s.a.clone(),
            port: None,
        }))
        .await;
    settle().await;
    assert_eq!(
        s.fake.calls(),
        vec![at(&s.a, "probe"), format!("mount {}", s.a.display())]
    );
    assert_eq!(s.sup.status().state, MountState::Mounted);
}

#[tokio::test(start_paused = true)]
async fn the_note_shows_while_mounted() {
    let s = setup();
    s.fake.set_note("only the moss user can read it");
    s.fake.fail_mounts(&["refused"]);
    s.sup.set(target(&s.a)).await;
    settle().await;
    let status = s.sup.status();
    assert_eq!(status.state, MountState::Error);
    assert_eq!(status.note, None);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let status = s.sup.status();
    assert_eq!(status.state, MountState::Mounted);
    assert_eq!(
        status.note.as_deref(),
        Some("only the moss user can read it")
    );
    s.sup.set(None).await;
    assert_eq!(s.sup.status().note, None);
}

#[tokio::test(start_paused = true)]
async fn the_state_is_the_export_mount_timer() {
    let s = setup();
    let schedules = Arc::new(Registry::new());
    s.sup.set_schedules(Arc::clone(&schedules));
    let mount = || {
        schedules
            .snapshot()
            .into_iter()
            .find(|e| e.id == SCHEDULE_ID)
            .and_then(|e| e.mount)
            .expect("export.mount")
    };
    assert_eq!(mount().state, MountState::Off);
    s.sup.set(target(&s.a)).await;
    settle().await;
    assert_eq!(mount().state, MountState::Mounted);
    assert_eq!(mount().path.as_deref(), Some(s.a.to_str().unwrap()));
    assert_eq!(mount(), s.sup.status());
}

// --- the mount folder ---------------------------------------------------

/// A backend whose table says the same for every folder, needing what
/// macOS needs.
struct Table(Found);

#[async_trait]
impl MountBackend for Table {
    fn unsupported(&self) -> Option<String> {
        None
    }
    fn needs(&self) -> Needs {
        NFS_NEEDS
    }
    fn unmount_advice(&self) -> &'static str {
        "unmount it (umount -f) and try again"
    }
    async fn probe(&self, _path: &Path) -> Found {
        self.0.clone()
    }
    async fn mount(&self, _target: &Target) -> Result<(), String> {
        Err("not in this test".into())
    }
    async fn unmount(&self, _path: &Path, _force: bool) -> Result<(), String> {
        Err("not in this test".into())
    }
    async fn check(&self, _target: &Target) -> Result<(), String> {
        Err("not in this test".into())
    }
}

#[track_caller]
fn refused(r: Result<(), String>, want: &str) {
    match r {
        Err(why) => assert!(why.contains(want), "{why:?} does not say {want:?}"),
        Ok(()) => panic!("accepted; want {want:?}"),
    }
}

#[tokio::test]
async fn the_mount_folder_checks() {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let data = base.join("data");
    let library = base.join("library");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&library).unwrap();
    let full = base.join("full");
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("x"), b"x").unwrap();
    let empty = base.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let file = base.join("file");
    std::fs::write(&file, b"x").unwrap();

    let roots = vec![library.to_string_lossy().into_owned()];
    let data_dir = data.to_string_lossy().into_owned();
    let nothing = Table(Found::Nothing);
    let check = |dir: &Path| {
        let dir = dir.to_string_lossy().into_owned();
        let (roots, data_dir, backend) = (roots.clone(), data_dir.clone(), &nothing);
        async move { check_path(&dir, &roots, &data_dir, backend).await }
    };

    check(&empty).await.expect("an empty folder");
    check(&base.join("new/mnt")).await.expect("a new folder");
    refused(check(Path::new("relative")).await, "absolute");
    refused(check(&data.join("mnt")).await, "inside the data folder");
    refused(check(&base).await, "contain");
    refused(check(&library.join("mnt")).await, "inside a library folder");
    refused(check(&full).await, "holds files");
    refused(check(&file).await, "not a folder");
    if our_uid() != 0 {
        refused(check(Path::new("/usr")).await, "belongs to another user");
        refused(
            check(Path::new("/usr/kownip-mount-test")).await,
            "cannot create the folder",
        );
        refused(
            check(Path::new("/Volumes/kownip-mount-test")).await,
            "/Volumes belongs to root",
        );
    }

    // What the mount table says.
    let full = full.to_string_lossy().into_owned();
    let empty = empty.to_string_lossy().into_owned();
    let ours = Table(Found::Kownip { owner: our_uid() });
    check_path(&full, &roots, &data_dir, &ours)
        .await
        .expect("a kownip mount of ours, with files in it");
    let theirs = Table(Found::Kownip {
        owner: our_uid() + 1,
    });
    refused(
        check_path(&empty, &roots, &data_dir, &theirs).await,
        "another user",
    );
    let other = Table(Found::Other("apfs from /dev/disk3".into()));
    refused(
        check_path(&empty, &roots, &data_dir, &other).await,
        "something else is mounted",
    );
    let dead = Table(Found::Unanswered("timed out".into()));
    refused(
        check_path(&empty, &roots, &data_dir, &dead).await,
        "umount -f",
    );
}

/// A backend with nothing mounted that does not need an own folder (FUSE
/// as root), with its own unmount advice.
struct AsRoot(Found);

#[async_trait]
impl MountBackend for AsRoot {
    fn unsupported(&self) -> Option<String> {
        None
    }
    fn needs(&self) -> Needs {
        Needs {
            own_folder: false,
            ..FUSE_NEEDS
        }
    }
    fn unmount_advice(&self) -> &'static str {
        "unmount it (fusermount3 -u -z <folder>) and try again"
    }
    async fn probe(&self, _path: &Path) -> Found {
        self.0.clone()
    }
    async fn mount(&self, _target: &Target) -> Result<(), String> {
        Err("not in this test".into())
    }
    async fn unmount(&self, _path: &Path, _force: bool) -> Result<(), String> {
        Err("not in this test".into())
    }
    async fn check(&self, _target: &Target) -> Result<(), String> {
        Err("not in this test".into())
    }
}

#[tokio::test]
async fn the_folder_checks_follow_what_the_backend_needs() {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let data = base.join("data").to_string_lossy().into_owned();
    let full = base.join("full");
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("x"), b"x").unwrap();
    let full = full.to_string_lossy().into_owned();
    let root = AsRoot(Found::Nothing);
    // A folder of another user is fine when the mount does not need an
    // own folder; the other checks stay.
    check_path("/usr/kownip-mount-test", &[], &data, &root)
        .await
        .expect("creatable by root");
    refused(check_path(&full, &[], &data, &root).await, "holds files");
    // The advice for a dead mount is the backend's.
    let dead = AsRoot(Found::Unanswered("ENOTCONN".into()));
    refused(
        check_path(&full, &[], &data, &dead).await,
        "fusermount3 -u -z",
    );
}
