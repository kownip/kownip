//! The NFS export: the file system against the export tree (lookup,
//! getattr, readdir with cookies), reads against the `/x/` bytes, refused
//! changes, an unavailable source, a hidden library, handles across
//! instances, listing without a source; the settings check and the
//! listener; and a real `mount_nfs` (ignored, macOS).

use std::collections::{BTreeMap, HashMap};
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use nfsserve::nfs::{fattr3, fileid3, filename3, ftype3, nfsstat3};
use nfsserve::vfs::NFSFileSystem;
use tokio::io::{AsyncRead, AsyncSeek, ReadBuf};

use super::ids::ROOT;
use super::{Fs, Nfs, Settings, Shared};
use crate::jobs::mount::tests::{Fake, FUSE_NEEDS};
use crate::jobs::mount::{MountBackend, Supervisor};
use crate::keys::{Credential, Keys, MacKey};
use crate::serve::fuse::{FuseOps, MAX_READ, ROOT_INO};
use crate::tree;
use crate::tree::fs::Tree;
use moss_catalog::Store;
use moss_jobs::schedules::MountState;
use moss_platform::config::nfs::{ENABLED_KEY, MOUNT_KEY_KEY, PATH_KEY};
use moss_platform::config::SettingValue;
use moss_platform::db::dbtest::TestDb;
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;
use moss_playback::mediabytes::Counter;
use moss_vodengine::storage::stream::{CheckError, Marker, OpenError, Opener, Stream, Unavailable};

/// The catalog time of every file.
const MTIME: Timestamp = Timestamp(1_700_000_000_000);
/// How many files the folder for paging holds.
const MANY: usize = 40;
/// The size of the big file on disk.
const BIG: usize = 3 << 20;
/// The size of the on-demand episode's stream.
const STREAM: usize = 1 << 20;
/// The bytes of the Heat file.
const HEAT: &[u8] = b"heat bytes 0123456789";

/// Patterned bytes, so a range read at the wrong offset does not match.
fn pattern(len: usize, seed: u32) -> Vec<u8> {
    (0..len as u32)
        .map(|i| (i.wrapping_mul(31).wrapping_add(seed) % 251) as u8)
        .collect()
}

/// A small deterministic generator for random ranges.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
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

/// An opener that counts every call, serving [`pattern`] bytes or failing
/// with `gone`.
struct Source {
    calls: AtomicUsize,
    opens: AtomicUsize,
    gone: Mutex<Option<Unavailable>>,
    runtime: tokio::runtime::Handle,
}

#[async_trait::async_trait]
impl Opener for Source {
    async fn check(&self, _marker: &Marker) -> Result<(), CheckError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match *self.gone.lock().expect("gone") {
            Some(reason) => Err(reason.into()),
            None => Ok(()),
        }
    }

    fn open(
        &self,
        _marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.opens.fetch_add(1, Ordering::SeqCst);
        if let Some(reason) = *self.gone.lock().expect("gone") {
            return Err(OpenError::Unavailable(reason));
        }
        Ok((
            Box::pin(std::io::Cursor::new(pattern(STREAM, 7))),
            self.runtime.clone(),
        ))
    }
}

/// Two users (`u-admin`, an admin, and `u-bob`, who may see only "Films")
/// and two libraries:
///
/// - Films: `Heat (1995)/Heat (1995).mkv`, `Big/Big.mkv` ([`BIG`] bytes) and
///   `Many/File NN.mkv` ([`MANY`] files);
/// - Shows: `Lost/Season 01/Lost S01E01.mkv` and the on-demand
///   `Lost/Season 01/Lost S01E02.kownip-stream` (shown as `... .mp4`).
struct Fixture {
    db: TestDb,
    store: Arc<Store>,
    keys: Keys,
    source: Arc<Source>,
    counter: Arc<Counter>,
    _films_root: tempfile::TempDir,
    _shows_root: tempfile::TempDir,
    films: String,
}

impl Fixture {
    async fn new() -> Fixture {
        let db = moss_platform::db::dbtest::open_test_db().await;
        add_users(&db).await;
        let store = Arc::new(Store::new(db.db().clone()));
        let films_root = tempfile::tempdir().expect("root");
        let shows_root = tempfile::tempdir().expect("root");
        let films = add_library(&store, "Films", films_root.path()).await;
        let shows = add_library(&store, "Shows", shows_root.path()).await;
        add_file(
            &store,
            &films,
            films_root.path(),
            "Heat (1995)/Heat (1995).mkv",
            HEAT,
        )
        .await;
        add_file(
            &store,
            &films,
            films_root.path(),
            "Big/Big.mkv",
            &pattern(BIG, 3),
        )
        .await;
        for i in 0..MANY {
            add_file(
                &store,
                &films,
                films_root.path(),
                &format!("Many/File {i:02}.mkv"),
                format!("file {i}").as_bytes(),
            )
            .await;
        }
        add_file(
            &store,
            &shows,
            shows_root.path(),
            "Lost/Season 01/Lost S01E01.mkv",
            b"lost one",
        )
        .await;
        let marker = Marker::Torrent {
            hash: "abc".into(),
            file: 3,
            size: STREAM as u64,
            name: "Lost.S01E02/lost.s01e02.mp4".into(),
        };
        add_marker(
            &db,
            &store,
            &shows,
            shows_root.path(),
            "Lost/Season 01/Lost S01E02.kownip-stream",
            &marker,
        )
        .await;
        let source = Arc::new(Source {
            calls: AtomicUsize::new(0),
            opens: AtomicUsize::new(0),
            gone: Mutex::new(None),
            runtime: tokio::runtime::Handle::current(),
        });
        Fixture {
            keys: Keys::new(db.db().clone()),
            db,
            store,
            source,
            counter: Counter::new(None),
            _films_root: films_root,
            _shows_root: shows_root,
            films,
        }
    }

    fn grants(&self) -> Grants {
        Grants(HashMap::from([(
            "u-bob".to_string(),
            vec![self.films.clone()],
        )]))
    }

    /// A new key for `user_id`.
    async fn key(&self, user_id: &str) -> Credential {
        let (key, secret) = self
            .keys
            .create("mount", user_id, Timestamp(1_000))
            .await
            .expect("key");
        Credential {
            id: key.id,
            key: MacKey::of(&secret),
        }
    }

    fn shared(&self, key: &str) -> Arc<Shared> {
        Arc::new(Shared::new(
            Arc::clone(&self.store),
            Some(Arc::new(self.grants())),
            Arc::clone(&self.counter),
            Some(Arc::clone(&self.source) as Arc<dyn Opener>),
            key,
        ))
    }

    /// A file system showing what the user of `key` sees.
    fn fs(&self, key: &str) -> Fs {
        Fs::new(self.shared(key))
    }

    /// The export paths and sizes of the files in `libraries` (every
    /// library's for `None`), as the tree has them.
    async fn tree_paths(&self, libraries: Option<&[&str]>) -> BTreeMap<String, u64> {
        tree::load(self.db.db())
            .await
            .expect("tree")
            .into_iter()
            .filter(|e| libraries.is_none_or(|l| l.contains(&e.library_id.as_str())))
            .map(|e| (e.path, e.size))
            .collect()
    }

    fn unwrapped(&self, settings: Settings) -> Nfs {
        Nfs::new(
            Arc::clone(&self.store),
            Some(Arc::new(self.grants())),
            Arc::clone(&self.counter),
            Some(Arc::clone(&self.source) as Arc<dyn Opener>),
            settings,
            moss_platform::background::Background::new(),
        )
    }

    /// The export with its mount on `fake`.
    fn nfs_on(&self, settings: Settings, fake: &Arc<Fake>) -> Arc<Nfs> {
        let mount = Supervisor::new(Arc::clone(fake) as Arc<dyn MountBackend>);
        Arc::new(self.unwrapped(settings).with_mount(mount))
    }
}

async fn add_users(db: &TestDb) {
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
}

/// A movie library `name` at `root`; returns its id.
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

/// A movie file `rel` in `library` holding `bytes` on disk; returns its id.
async fn add_file(store: &Store, library: &str, root: &Path, rel: &str, bytes: &[u8]) -> String {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    std::fs::write(&path, bytes).expect("write");
    add_row(store, library, rel, bytes.len() as u64).await
}

/// The catalog row of a movie file `rel` of `size` bytes; returns its id.
async fn add_row(store: &Store, library: &str, rel: &str, size: u64) -> String {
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
        size: i64::try_from(size).expect("size"),
        mtime: MTIME,
        version: "v1".to_string(),
        ..moss_catalog::VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    file.id
}

/// An on-demand file: the marker `rel` for `marker`, recorded as the scan
/// records it; returns its id.
async fn add_marker(
    db: &TestDb,
    store: &Store,
    library: &str,
    root: &Path,
    rel: &str,
    marker: &Marker,
) -> String {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    std::fs::write(&path, serde_json::to_string(marker).expect("marker")).expect("write");
    let size = match marker {
        Marker::Torrent { size, .. } => *size,
        _ => unreachable!("the tests use torrent markers"),
    };
    let id = add_row(store, library, rel, size).await;
    moss_vodengine::storage::stream_sources::record(db.db(), &id, marker, 1)
        .await
        .expect("record");
    id
}

fn name(text: &str) -> filename3 {
    text.as_bytes().into()
}

/// The status as its number, which compares.
fn st<T>(r: Result<T, nfsstat3>) -> Result<T, u32> {
    r.map_err(|e| e as u32)
}

/// One walked entry.
#[derive(Debug, Clone)]
struct Walked {
    id: fileid3,
    attr: fattr3,
}

/// Every entry under the root by export path (folders end in `/`), read
/// with READDIR `page` entries at a time, following the cookie.
async fn walk(fs: &Fs, page: usize) -> BTreeMap<String, Walked> {
    let mut out = BTreeMap::new();
    let mut queue = vec![(ROOT, String::new())];
    while let Some((dir, prefix)) = queue.pop() {
        for (entry_name, walked) in read_all(fs, dir, page).await {
            let path = format!("{prefix}{entry_name}");
            if matches!(walked.attr.ftype, ftype3::NF3DIR) {
                queue.push((walked.id, format!("{path}/")));
                out.insert(format!("{path}/"), walked);
            } else {
                out.insert(path, walked);
            }
        }
    }
    out
}

/// Every entry of `dir`, READDIR `page` at a time; checks the pages come in
/// order after the cookie and the last one says it is the end.
async fn read_all(fs: &Fs, dir: fileid3, page: usize) -> Vec<(String, Walked)> {
    let mut out: Vec<(String, Walked)> = Vec::new();
    let mut cookie = 0;
    for _ in 0..10_000 {
        let result = fs.readdir(dir, cookie, page).await.expect("readdir");
        assert!(result.entries.len() <= page);
        for entry in &result.entries {
            assert!(entry.fileid > cookie, "ids come in order after the cookie");
            assert_eq!(entry.attr.fileid, entry.fileid);
            out.push((
                String::from_utf8(entry.name.0.clone()).expect("utf-8"),
                Walked {
                    id: entry.fileid,
                    attr: entry.attr,
                },
            ));
        }
        if result.end {
            return out;
        }
        assert!(
            !result.entries.is_empty(),
            "a page that is not the end is empty"
        );
        cookie = result.entries.last().expect("entry").fileid;
    }
    panic!("readdir never ended");
}

/// The file paths of a walk with their sizes.
fn files_of(walked: &BTreeMap<String, Walked>) -> BTreeMap<String, u64> {
    walked
        .iter()
        .filter(|(path, _)| !path.ends_with('/'))
        .map(|(path, w)| (path.clone(), w.attr.size))
        .collect()
}

/// Looks `path` (`/`-separated, from the root) up.
async fn lookup_path(fs: &Fs, path: &str) -> Result<fileid3, nfsstat3> {
    let mut id = ROOT;
    for part in path.split('/').filter(|p| !p.is_empty()) {
        id = fs.lookup(id, &name(part)).await?;
    }
    Ok(id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_library_is_invisible() {
    let fx = Fixture::new().await;
    let admin = fx.key("u-admin").await;
    let bob = fx.key("u-bob").await;
    let fs = fx.fs(&bob.id);
    let walked = walk(&fs, 1000).await;
    assert_eq!(
        files_of(&walked),
        fx.tree_paths(Some(&[fx.films.as_str()])).await
    );
    assert!(walked.keys().all(|p| p.starts_with("Films/")), "{walked:?}");
    assert_eq!(
        st(fs.lookup(ROOT, &name("Shows")).await),
        Err(nfsstat3::NFS3ERR_NOENT as u32)
    );
    // Handles of the admin's mount name nothing bob may see.
    let other = fx.fs(&admin.id);
    let stale = Err(nfsstat3::NFS3ERR_STALE as u32);
    for path in [
        "Shows",
        "Shows/Lost/Season 01",
        "Shows/Lost/Season 01/Lost S01E01.mkv",
    ] {
        let id = lookup_path(&other, path).await.expect(path);
        let handle = other.id_to_fh(id);
        let mine = fs.fh_to_id(&handle).expect("the handle decodes");
        assert_eq!(st(fs.getattr(mine).await.map(|_| ())), stale, "{path}");
        assert_eq!(st(fs.read(mine, 0, 10).await.map(|_| ())), stale, "{path}");
        // A file handle is not a folder whatever it names (its tag says
        // so); everything else on a hidden handle is stale.
        let listed = if path.ends_with(".mkv") {
            Err(nfsstat3::NFS3ERR_NOTDIR as u32)
        } else {
            stale
        };
        assert_eq!(
            st(fs.readdir(mine, 0, 10).await.map(|_| ())),
            listed,
            "{path}"
        );
    }
}

// --- settings and the listener ---------------------------------------

fn text(v: &str) -> SettingValue {
    SettingValue::Text(v.to_string())
}

/// A port nothing listens on now.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

// --- the library mount ------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mount_served_in_process_needs_a_key_but_not_the_export() {
    let fx = Fixture::new().await;
    let key = fx.key("u-admin").await;
    let dir = tempfile::tempdir().expect("dir");
    let mnt = std::fs::canonicalize(dir.path()).expect("dir").join("mnt");
    let with = |enabled: bool, key: &str| Settings {
        enabled,
        port: free_port(),
        key: key.to_string(),
        mount_path: mnt.to_string_lossy().into_owned(),
    };
    // A backend that serves the tree itself (Linux FUSE).
    let fake = Fake::needing(FUSE_NEEDS);
    let nfs = fx.nfs_on(Settings::default(), &fake);
    let (blamed, why) = nfs.check(&with(false, "")).await.expect_err("no key");
    assert_eq!(blamed, PATH_KEY);
    assert!(
        why.contains(MOUNT_KEY_KEY) && !why.contains(ENABLED_KEY),
        "{why}"
    );
    nfs.check(&with(false, &key.id))
        .await
        .expect("a key and a new folder, the export off");

    // Mounted with the export off, and no port.
    let nfs = fx.nfs_on(with(false, &key.id), &fake);
    nfs.apply().await;
    let mut changes = nfs.mount().changes();
    tokio::time::timeout(
        Duration::from_secs(10),
        changes.wait_for(|s| s.state == MountState::Mounted),
    )
    .await
    .expect("mounted in time")
    .expect("the mount task runs");
    assert!(!nfs.status().listening, "the export stays off");
    assert!(fake.is_mounted(&mnt));
    assert!(
        fake.calls().contains(&format!("mount {}", mnt.display())),
        "{:?}",
        fake.calls()
    );
    // Turning the export on and off leaves the mount alone.
    nfs.set_setting(ENABLED_KEY, &text("true"));
    nfs.apply().await;
    assert!(nfs.status().listening);
    nfs.set_setting(ENABLED_KEY, &text("false"));
    nfs.apply().await;
    assert!(fake.is_mounted(&mnt));
    let unmounts = fake
        .calls()
        .iter()
        .filter(|c| c.starts_with("unmount"))
        .count();
    assert_eq!(unmounts, 0, "{:?}", fake.calls());
    // No key: unmounted.
    nfs.set_setting(MOUNT_KEY_KEY, &text(""));
    nfs.apply().await;
    assert!(!fake.is_mounted(&mnt));
    assert_eq!(nfs.mount().status().state, MountState::Off);
    nfs.close().await;
}

/// Every entry under the root by path (folders end in `/`) with its inode,
/// read with the FUSE answers one entry per call, resuming at each entry's
/// offset; checks each folder starts with `.` and `..`.
async fn fuse_walk(ops: &FuseOps) -> BTreeMap<String, (u64, bool)> {
    let mut out = BTreeMap::new();
    let mut queue = vec![(ROOT_INO, ROOT_INO, String::new())];
    while let Some((dir, parent, prefix)) = queue.pop() {
        let mut offset = 0;
        let mut names = Vec::new();
        loop {
            let entries = ops.readdir(dir, offset).await.expect("readdir");
            let Some(entry) = entries.first() else {
                break;
            };
            assert!(entry.next > offset, "offsets go forward");
            offset = entry.next;
            names.push((entry.name.clone(), entry.ino, entry.dir));
        }
        assert_eq!(names[0], (b".".to_vec(), dir, true));
        assert_eq!(names[1], (b"..".to_vec(), parent, true));
        for (entry_name, ino, is_dir) in names.into_iter().skip(2) {
            assert!(ino > 2, "a child inode is never 0, 1 or 2");
            let path = format!("{prefix}{}", String::from_utf8(entry_name).expect("utf-8"));
            if is_dir {
                queue.push((ino, dir, format!("{path}/")));
                out.insert(format!("{path}/"), (ino, true));
            } else {
                out.insert(path, (ino, false));
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fuse_inodes_are_the_nfs_file_ids() {
    let fx = Fixture::new().await;
    let admin = fx.key("u-admin").await;
    let fs = fx.fs(&admin.id);
    let walked = walk(&fs, 1000).await;
    // A tree of its own, as the FUSE mount has: the ids are the same.
    let ops = FuseOps::new(Tree::new(fx.shared(&admin.id)));
    let root = ops.getattr(ROOT_INO).await.expect("root");
    assert_eq!((root.ino, root.dir), (ROOT, true));
    let fused = fuse_walk(&ops).await;
    let nfs_ids: BTreeMap<String, (u64, bool)> = walked
        .iter()
        .map(|(path, w)| (path.clone(), (w.id, path.ends_with('/'))))
        .collect();
    assert_eq!(
        fused, nfs_ids,
        "the FUSE tree is the NFS tree, inode for id"
    );
    for (path, w) in &walked {
        let view = ops.getattr(w.id).await.expect(path);
        assert_eq!(view.size, w.attr.size, "{path}");
    }
    // A lookup by name finds the same inode.
    let films = walked["Films/"].id;
    let heat = ops.lookup(films, b"Heat (1995)").await.expect("heat");
    assert_eq!(heat.ino, walked["Films/Heat (1995)/"].id);
    assert_eq!(ops.lookup(films, b".").await.expect(".").ino, films);
    assert_eq!(ops.lookup(films, b"..").await.expect("..").ino, ROOT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fuse_reads_match_the_nfs_reads_and_errors_are_errno() {
    let fx = Fixture::new().await;
    let admin = fx.key("u-admin").await;
    let fs = fx.fs(&admin.id);
    let ops = FuseOps::new(Tree::new(fx.shared(&admin.id)));
    let walked = walk(&fs, 1000).await;
    // The kernel looks every name up before it uses the inode; an id this
    // tree has not given out is stale.
    let mut big = ROOT_INO;
    for part in ["Films", "Big", "Big.mkv"] {
        big = ops.lookup(big, part.as_bytes()).await.expect(part).ino;
    }
    assert_eq!(big, walked["Films/Big/Big.mkv"].id);
    let size = BIG as u64;
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for _ in 0..20 {
        let offset = rng.below(size);
        let count = 1 + u32::try_from(rng.below(2 << 20)).expect("count");
        let data = ops.read(big, offset, count).await.expect("read");
        // Full reads up to MAX_READ, short only at the end of the file.
        let end = (offset + u64::from(count.min(MAX_READ))).min(size);
        assert_eq!(data.len() as u64, end - offset, "at {offset}");
        let (want, _) = fs
            .read(big, offset, u32::try_from(end - offset).expect("len"))
            .await
            .expect("nfs read");
        assert!(data == want, "{count} bytes at {offset} differ");
    }
    assert!(ops.read(big, size + 1, 10).await.expect("past").is_empty());

    use rustix::io::Errno;
    let films = walked["Films/"].id;
    let errno = |e: Errno| e.raw_os_error();
    assert_eq!(ops.lookup(films, b"nope").await, Err(errno(Errno::NOENT)));
    assert_eq!(ops.open(films, 0).await, Err(errno(Errno::ISDIR)));
    assert_eq!(ops.open(big, 1).await, Err(errno(Errno::ROFS)), "O_WRONLY");
    assert_eq!(ops.open(big, 2).await, Err(errno(Errno::ROFS)), "O_RDWR");
    assert_eq!(ops.open(big, 0).await, Ok(()));
    assert_eq!(
        ops.readdir(big, 0).await.map(|_| ()),
        Err(errno(Errno::NOTDIR))
    );
    // An id that names nothing: ESTALE, so the kernel looks the path up
    // again.
    let gone = (1 << 62) | 12_345;
    assert_eq!(
        ops.getattr(gone).await.map(|_| ()),
        Err(errno(Errno::STALE))
    );
}

// --- a real mount ------------------------------------------------------

/// A stream over a file on disk that counts range fetches: a read that
/// does not start where this stream's previous read ended is a new fetch,
/// as it would be a new range request to a network source.
struct Counted {
    file: tokio::fs::File,
    pos: u64,
    next: Option<u64>,
    stats: Arc<Fetches>,
}

#[derive(Default)]
struct Fetches {
    opens: AtomicUsize,
    fetches: AtomicUsize,
    bytes: AtomicU64,
}

impl AsyncRead for Counted {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        let polled = Pin::new(&mut this.file).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = polled {
            let n = (buf.filled().len() - before) as u64;
            if n > 0 {
                if this.next != Some(this.pos) {
                    this.stats.fetches.fetch_add(1, Ordering::SeqCst);
                }
                this.pos += n;
                this.next = Some(this.pos);
                this.stats.bytes.fetch_add(n, Ordering::SeqCst);
            }
        }
        polled
    }
}

impl AsyncSeek for Counted {
    fn start_seek(self: Pin<&mut Self>, position: SeekFrom) -> std::io::Result<()> {
        Pin::new(&mut self.get_mut().file).start_seek(position)
    }

    fn poll_complete(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<u64>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.file).poll_complete(cx);
        if let Poll::Ready(Ok(at)) = polled {
            this.pos = at;
        }
        polled
    }
}

impl Stream for Counted {}

/// Serves every marker from the file `path`, counting fetches.
struct CountingSource {
    path: PathBuf,
    stats: Arc<Fetches>,
    runtime: tokio::runtime::Handle,
}

#[async_trait::async_trait]
impl Opener for CountingSource {
    async fn check(&self, _marker: &Marker) -> Result<(), CheckError> {
        Ok(())
    }

    fn open(
        &self,
        _marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        self.stats.opens.fetch_add(1, Ordering::SeqCst);
        let file = std::fs::File::open(&self.path).map_err(|e| OpenError::Failed(e.to_string()))?;
        Ok((
            Box::pin(Counted {
                file: tokio::fs::File::from_std(file),
                pos: 0,
                next: None,
                stats: Arc::clone(&self.stats),
            }),
            self.runtime.clone(),
        ))
    }
}

/// A mount at `dir`, unmounted when dropped (also when the test fails).
struct Mounted {
    dir: PathBuf,
}

impl Mounted {
    async fn mount(port: u16, dir: &Path) -> Mounted {
        let options = format!(
            "vers=3,tcp,port={port},mountport={port},soft,rdonly,nolocks,rsize=131072,\
             acregmin=60,acregmax=120,acdirmin=1,acdirmax=1"
        );
        let target = dir.to_path_buf();
        let out = tokio::task::spawn_blocking(move || {
            std::process::Command::new("/sbin/mount_nfs")
                .args(["-o", &options, "localhost:/"])
                .arg(target)
                .output()
        })
        .await
        .expect("mount task")
        .expect("run mount_nfs");
        assert!(
            out.status.success(),
            "mount_nfs failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Mounted {
            dir: dir.to_path_buf(),
        }
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        let plain = std::process::Command::new("/sbin/umount")
            .arg(&self.dir)
            .status();
        if !plain.is_ok_and(|s| s.success()) {
            let forced = std::process::Command::new("/sbin/umount")
                .arg("-f")
                .arg(&self.dir)
                .status();
            if !forced.is_ok_and(|s| s.success()) {
                eprintln!("could not unmount {}", self.dir.display());
            }
        }
    }
}

/// Runs `program args`; returns whether it succeeded, its stdout and its
/// stderr.
async fn run(program: &str, args: &[&str]) -> (bool, Vec<u8>, String) {
    let command = program.to_string();
    let argv: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    let out = tokio::task::spawn_blocking(move || {
        std::process::Command::new(&command).args(&argv).output()
    })
    .await
    .expect("command task")
    .unwrap_or_else(|e| panic!("run {program}: {e}"));
    (
        out.status.success(),
        out.stdout,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The seconds `dd` reports in "N bytes transferred in S secs".
fn dd_seconds(stderr: &str) -> f64 {
    stderr
        .split(" transferred in ")
        .nth(1)
        .and_then(|after| after.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no dd time: {stderr}"))
}

/// The most range fetches `ffprobe` may cause on an on-demand file through
/// a mount. A fetch is counted whenever a stream's read does not continue
/// its last one, so it is near the number of READs: the client's read-ahead
/// sends them at once and they spread over the reader's streams. Measured
/// (2026-12): 14 on a 1.7 MB MP4, 13 on a 90 MB MKV, 29 on a 7.2 GB MP4.
const PROBE_FETCHES: usize = 48;
/// The most bytes those fetches may total: the headers and the client's
/// read-ahead, never the file. Measured: the whole 1.7 MB file, 2 MiB of the
/// MKV, 4 MiB of the 7.2 GB MP4.
const PROBE_BYTES: u64 = 8 << 20;

/// Mounts the export with `mount_nfs` and checks it like a user would:
/// `ls -R`, a ranged read, `touch` refused, `dd` of 4 GiB three times (each
/// over 1 GB/s, each on a fresh mount so the client's cache does not serve
/// it), and the range fetches `ffprobe` makes on an on-demand file.
///
/// The big file is `KOWNIP_TEST_NFS_BIG` (at least 4 GiB), the probed one
/// `KOWNIP_TEST_NFS_PROBE` (an MP4 or MKV); both are only read. Needs
/// macOS; no root. Run with `KOWNIP_TEST_NFS_BIG=... KOWNIP_TEST_NFS_PROBE=...
/// cargo test --release -p moss-files --lib serve::nfs::tests::a_real_mount -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "mounts with mount_nfs (macOS); run with --ignored"]
async fn a_real_mount_lists_reads_refuses_and_is_fast() {
    const GIB4: u64 = 4 << 30;
    let file_of = |var: &str| {
        std::env::var_os(var)
            .map(PathBuf::from)
            .unwrap_or_else(|| panic!("set {var} to a media file"))
    };
    let big_path = file_of("KOWNIP_TEST_NFS_BIG");
    let probe_path = file_of("KOWNIP_TEST_NFS_PROBE");
    let big_path = std::fs::canonicalize(&big_path).expect("the big test file");
    let probe_path = std::fs::canonicalize(&probe_path).expect("the probed test file");
    let big_size = std::fs::metadata(&big_path).expect("big").len();
    assert!(big_size >= GIB4, "{} is under 4 GiB", big_path.display());
    let probe_size = std::fs::metadata(&probe_path).expect("probe").len();

    let db = moss_platform::db::dbtest::open_test_db().await;
    add_users(&db).await;
    let store = Arc::new(Store::new(db.db().clone()));
    // The big file's own folder is a library (only read; nothing is
    // written there), the rest a temporary one.
    let big_root = big_path.parent().expect("parent");
    let big_name = big_path
        .file_name()
        .and_then(|n| n.to_str())
        .expect("name")
        .to_string();
    let media = add_library(&store, "Media", big_root).await;
    add_row(&store, &media, &big_name, big_size).await;
    let root = tempfile::tempdir().expect("root");
    let films = add_library(&store, "Films", root.path()).await;
    let small = pattern(300_000, 11);
    add_file(&store, &films, root.path(), "Small/Small.mkv", &small).await;
    let probe_marker = Marker::Torrent {
        hash: "def".into(),
        file: 0,
        size: probe_size,
        name: "Probe/probe.mp4".into(),
    };
    add_marker(
        &db,
        &store,
        &films,
        root.path(),
        "Probe/Probe.kownip-stream",
        &probe_marker,
    )
    .await;
    let keys = Keys::new(db.db().clone());
    let (key, _) = keys
        .create("mount", "u-admin", Timestamp(1_000))
        .await
        .expect("key");
    let stats = Arc::new(Fetches::default());
    let source = Arc::new(CountingSource {
        path: probe_path.clone(),
        stats: Arc::clone(&stats),
        runtime: tokio::runtime::Handle::current(),
    });
    let port = free_port();
    let nfs = Arc::new(Nfs::new(
        Arc::clone(&store),
        None,
        Counter::new(None),
        Some(source as Arc<dyn Opener>),
        Settings {
            enabled: true,
            port,
            key: key.id.clone(),
            mount_path: String::new(),
        },
        moss_platform::background::Background::new(),
    ));
    nfs.apply().await;
    assert!(nfs.status().listening, "{:?}", nfs.status());

    // Under /tmp, owned by this user, so mount_nfs needs no root.
    let dir = tempfile::Builder::new()
        .prefix("kownip-nfs-")
        .tempdir_in("/tmp")
        .expect("mount dir");
    let mnt = std::fs::canonicalize(dir.path()).expect("mount dir");
    let at = |rel: &str| mnt.join(rel).to_string_lossy().into_owned();

    {
        let _mounted = Mounted::mount(port, &mnt).await;
        let (ok, listing, err) = run("/bin/ls", &["-R", &at("")]).await;
        assert!(ok, "ls -R: {err}");
        let listing = String::from_utf8_lossy(&listing);
        for want in [
            "Media",
            "Films",
            big_name.as_str(),
            "Small.mkv",
            "Probe.mp4",
        ] {
            assert!(listing.contains(want), "ls -R has no {want}:\n{listing}");
        }
        let (ok, cat, err) = run("/bin/cat", &[&at("Films/Small/Small.mkv")]).await;
        assert!(ok, "cat: {err}");
        assert!(cat == small, "cat read other bytes");
        // A range: 1000 bytes at 123456.
        let path = PathBuf::from(at("Films/Small/Small.mkv"));
        let range = tokio::task::spawn_blocking(move || {
            use std::io::{Read, Seek};
            let mut f = std::fs::File::open(path).expect("open");
            f.seek(SeekFrom::Start(123_456)).expect("seek");
            let mut buf = vec![0; 1000];
            f.read_exact(&mut buf).expect("read");
            buf
        })
        .await
        .expect("range");
        assert!(range == small[123_456..124_456], "the range differs");
        let (ok, _, _) = run("/usr/bin/touch", &[&at("Films/new.mkv")]).await;
        assert!(!ok, "touch made a file");
        let (ok, _, _) = run("/usr/bin/touch", &[&at("Films/Small/Small.mkv")]).await;
        assert!(!ok, "touch changed a file");
    }

    // dd of 4 GiB, each on a fresh mount.
    let mut rates = Vec::new();
    for _ in 0..3 {
        let _mounted = Mounted::mount(port, &mnt).await;
        let input = format!("if={}", at(&format!("Media/{big_name}")));
        let (ok, _, err) = run("/bin/dd", &[&input, "of=/dev/null", "bs=1m", "count=4096"]).await;
        assert!(ok, "dd: {err}");
        rates.push(GIB4 as f64 / dd_seconds(&err) / 1e9);
    }

    // ffprobe on the on-demand file, on a fresh mount.
    let (ok, probed, err) = {
        let _mounted = Mounted::mount(port, &mnt).await;
        run(
            "ffprobe",
            &[
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "csv=p=0",
                &at("Films/Probe/Probe.mp4"),
            ],
        )
        .await
    };
    nfs.close().await;
    assert!(ok, "ffprobe: {err}");

    let fetches = stats.fetches.load(Ordering::SeqCst);
    let opens = stats.opens.load(Ordering::SeqCst);
    let fetched = stats.bytes.load(Ordering::SeqCst);
    println!(
        "dd 4 GiB: {}",
        rates
            .iter()
            .map(|r| format!("{r:.2} GB/s"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "ffprobe {} ({probe_size} bytes, duration {}): {fetches} range fetches, {opens} opens, {fetched} bytes fetched",
        probe_path.display(),
        String::from_utf8_lossy(&probed).trim()
    );
    for rate in &rates {
        assert!(*rate > 1.0, "dd ran at {rate:.2} GB/s: {rates:?}");
    }
    assert!(
        fetches <= PROBE_FETCHES,
        "ffprobe made {fetches} range fetches (bound {PROBE_FETCHES})"
    );
    assert!(
        fetched <= PROBE_BYTES,
        "ffprobe fetched {fetched} bytes (bound {PROBE_BYTES})"
    );
}
