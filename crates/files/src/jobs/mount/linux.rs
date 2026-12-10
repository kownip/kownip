//! The Linux backend: moss serves its library tree ([`crate::core::tree::fs`])
//! itself, over FUSE, with `fuser` (built with the `fuse` cargo feature).
//!
//! - **No NFS, no libfuse.** The tree is served in-process: the NFS export
//!   need not be on ([`Needs::export`] is false). `fuser` is built without
//!   its `libfuse` features, so it mounts in pure Rust: as root with
//!   `mount(2)` on `/dev/fuse`, otherwise through the setuid `fusermount3`
//!   (the `fuse3` package). Nothing links to libfuse.
//! - **Read-only.** The mount is `ro,nodev,nosuid,noatime`; the kernel
//!   refuses changes before they reach moss, and every change that does
//!   reach it is `EROFS` ([`crate::serve::fuse`]). Reads are up to 1 MiB
//!   (`max_read`, and the kernel's read-ahead).
//! - **No blocking.** Each request is answered by a task on the tokio
//!   runtime ([`FuseFs`]); the `fuser` threads only hand requests over, so
//!   reads run concurrently and a slow read holds no thread.
//! - **Who can read.** With `allow_other` every user (Plex, Jellyfin in
//!   another container) can read the mount; FUSE allows it to root, and to
//!   other users when `/etc/fuse.conf` has `user_allow_other`. Without it
//!   only the user moss runs as can read it, which the status says
//!   ([`MountBackend::note`]).
//! - **Stale mounts.** A mount whose server died (moss killed) stays in the
//!   mount table and answers `ENOTCONN`. A mount at the folder that this
//!   process does not serve fails [`MountBackend::check`], so the
//!   supervisor force-unmounts it (lazily: `umount2(MNT_DETACH)` as root,
//!   `fusermount3 -u -z` otherwise) and mounts again.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use fuser::{
    BackgroundSession, Config, Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags,
    Generation, INodeNo, KernelConfig, LockOwner, MountOption, OpenFlags, ReplyAttr, ReplyData,
    ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs, ReplyWrite, ReplyXattr,
    Request, SessionACL,
};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use super::blocking::Blocking;
use super::mountinfo;
use super::{Found, MountBackend, Needs, Target};
use crate::core::tree::fs::{Shared, Tree};
use crate::serve::fuse::{self, FuseOps, View, MAX_READ};

/// The unprivileged FUSE mount helper.
const FUSERMOUNT: &str = "fusermount3";
/// The mount table of this process's mount namespace.
const MOUNTINFO: &str = "/proc/self/mountinfo";
/// The FUSE configuration.
const FUSE_CONF: &str = "/etc/fuse.conf";
/// How often files unused for [`crate::core::tree::fs::IDLE_CLOSE`] are
/// closed.
const SWEEP_EVERY: Duration = Duration::from_secs(60);
/// The `fuser` threads that read requests from the kernel. They only hand
/// requests to the runtime, so a few are enough.
const FUSE_THREADS: usize = 4;

/// The Linux backend.
pub struct Linux {
    shared: Arc<Shared>,
    /// The mounts this process serves, by folder.
    served: Mutex<HashMap<PathBuf, Served>>,
    /// The mount table reads and folder looks, bounded (a hung mount).
    blocking: Blocking,
    /// Whether moss runs as root.
    root: bool,
    /// Whether mounts are made with `allow_other`.
    allow_other: bool,
}

/// One mount this process serves.
struct Served {
    session: BackgroundSession,
    tree: Tree,
    /// Closes idle files.
    sweep: JoinHandle<()>,
}

impl Linux {
    /// A backend serving `shared`. Reads `/etc/fuse.conf` once to decide
    /// on `allow_other`.
    pub fn new(shared: Arc<Shared>) -> Linux {
        let root = rustix::process::geteuid().is_root();
        let user_allow_other = std::fs::read_to_string(FUSE_CONF)
            .map(|text| mountinfo::user_allow_other(&text))
            .unwrap_or(false);
        Linux {
            shared,
            served: Mutex::new(HashMap::new()),
            blocking: Blocking::default(),
            root,
            allow_other: root || user_allow_other,
        }
    }

    /// The `fuser` configuration of a mount.
    fn config(&self) -> Config {
        let mut config = Config::default();
        config.mount_options = vec![
            MountOption::RO,
            MountOption::FSName(mountinfo::SOURCE.to_string()),
            MountOption::Subtype(mountinfo::SOURCE.to_string()),
            MountOption::NoDev,
            MountOption::NoSuid,
            MountOption::NoAtime,
            MountOption::CUSTOM(format!("max_read={MAX_READ}")),
        ];
        config.acl = if self.allow_other {
            SessionACL::All
        } else {
            SessionACL::Owner
        };
        config.n_threads = Some(FUSE_THREADS);
        config.clone_fd = true;
        config
    }

    /// Whether this process serves the mount at `path`.
    fn serves(&self, path: &Path) -> bool {
        self.served.lock().expect("fuse served").contains_key(path)
    }
}

/// What the mount table says is at `path`, on this thread.
fn probe_blocking(path: &Path) -> Found {
    match std::fs::read_to_string(MOUNTINFO) {
        Ok(text) => mountinfo::found(&text, path),
        Err(e) => Found::Unanswered(format!("cannot read {MOUNTINFO}: {e}")),
    }
}

/// Whether `error` says nothing is mounted at the folder.
fn not_mounted(error: rustix::io::Errno) -> bool {
    error == rustix::io::Errno::INVAL || error == rustix::io::Errno::NOENT
}

/// Runs `fusermount3 -u -z path`; `Ok` also when nothing is mounted there.
/// The command is killed when the future is dropped (a timeout).
async fn fusermount_unmount(path: &Path) -> Result<(), String> {
    let out = tokio::time::timeout(
        super::UNMOUNT_COMMAND_TIMEOUT,
        tokio::process::Command::new(FUSERMOUNT)
            .args([OsStr::new("-u"), OsStr::new("-z"), path.as_os_str()])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| {
        format!(
            "{FUSERMOUNT} timed out after {} s",
            super::UNMOUNT_COMMAND_TIMEOUT.as_secs()
        )
    })?
    .map_err(|e| format!("cannot run {FUSERMOUNT}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let message = stderr.trim();
    // "entry for /x not found in /etc/mtab", "... Invalid argument": not
    // mounted (any more).
    if message.contains("not found in") || message.contains("Invalid argument") {
        return Ok(());
    }
    Err(if message.is_empty() {
        format!("{FUSERMOUNT} failed ({})", out.status)
    } else {
        message.to_string()
    })
}

#[async_trait]
impl MountBackend for Linux {
    fn unsupported(&self) -> Option<String> {
        None
    }

    fn needs(&self) -> Needs {
        Needs {
            // The tree is served in-process.
            export: false,
            // Without a key the tree shows nothing; showing everything
            // would pass by the libraries' access rules.
            key: true,
            // Root may mount anywhere; others mount through fusermount3,
            // which needs a folder they own.
            own_folder: !self.root,
        }
    }

    fn unmount_advice(&self) -> &'static str {
        "unmount it (fusermount3 -u -z <folder>) and try again"
    }

    fn note(&self) -> Option<String> {
        if self.allow_other {
            return None;
        }
        let uid = rustix::process::geteuid().as_raw();
        Some(format!(
            "only the user kownip runs as (uid {uid}) can read the mount; to let other users \
             and apps read it, add user_allow_other to {FUSE_CONF} or run kownip as root"
        ))
    }

    async fn probe(&self, path: &Path) -> Found {
        let path = path.to_path_buf();
        match self.blocking.run(move || probe_blocking(&path)).await {
            Ok(found) => found,
            Err(why) => Found::Unanswered(why),
        }
    }

    async fn mount(&self, target: &Target) -> Result<(), String> {
        // The supervisor unmounts before it mounts again; a session still
        // here is stopped first, so a folder is served once.
        let old = self
            .served
            .lock()
            .expect("fuse served")
            .remove(&target.path);
        if let Some(old) = old {
            stop(old).await?;
        }
        let tree = Tree::new(Arc::clone(&self.shared));
        let fs = FuseFs::new(FuseOps::new(tree.clone()), Handle::current());
        let config = self.config();
        let path = target.path.clone();
        // A dropped future (a timeout) drops the session when the mount
        // returns, which unmounts it.
        let session = tokio::task::spawn_blocking(move || fuser::spawn_mount(fs, &path, &config))
            .await
            .map_err(|e| format!("the mount failed: {e}"))?
            .map_err(|e| e.to_string())?;
        let sweep = {
            let tree = tree.clone();
            tokio::spawn(async move {
                let mut every = tokio::time::interval(SWEEP_EVERY);
                every.tick().await;
                loop {
                    every.tick().await;
                    tree.close_idle(Instant::now());
                }
            })
        };
        self.served.lock().expect("fuse served").insert(
            target.path.clone(),
            Served {
                session,
                tree,
                sweep,
            },
        );
        Ok(())
    }

    async fn unmount(&self, path: &Path, force: bool) -> Result<(), String> {
        let served = self.served.lock().expect("fuse served").remove(path);
        if let Some(served) = served {
            return stop(served).await;
        }
        if !force {
            return Ok(());
        }
        // A mount this process does not serve: left by a moss that died.
        if self.root {
            let path = path.to_path_buf();
            let result = self
                .blocking
                .run(move || rustix::mount::unmount(&path, rustix::mount::UnmountFlags::DETACH))
                .await?;
            return match result {
                Ok(()) => Ok(()),
                Err(e) if not_mounted(e) => Ok(()),
                Err(e) => Err(format!("cannot unmount: {e}")),
            };
        }
        fusermount_unmount(path).await
    }

    async fn check(&self, target: &Target) -> Result<(), String> {
        if !self.serves(&target.path) {
            return Err("the mount at the folder is not served by this process".to_string());
        }
        let path = target.path.clone();
        self.blocking
            .run(move || {
                match probe_blocking(&path) {
                    Found::Kownip { .. } => {}
                    Found::Nothing => return Err("the folder is not mounted".to_string()),
                    Found::Other(what) => return Err(format!("something else is mounted: {what}")),
                    Found::Unanswered(why) => return Err(why),
                }
                // Folder attributes are kept for 1 s, so this asks moss; a
                // dead connection answers ENOTCONN.
                let mut entries = std::fs::read_dir(&path).map_err(|e| e.to_string())?;
                match entries.next() {
                    Some(Err(e)) => Err(e.to_string()),
                    _ => Ok(()),
                }
            })
            .await?
    }
}

/// Stops serving `served`: reads under way are cancelled, the mount is
/// unmounted (lazily, so a reader that holds a file open does not keep the
/// folder mounted) and its session ends.
async fn stop(served: Served) -> Result<(), String> {
    served.sweep.abort();
    served.tree.stop();
    let session = served.session;
    let result = tokio::task::spawn_blocking(move || session.umount_and_join())
        .await
        .map_err(|e| format!("the unmount failed: {e}"))?;
    match result {
        Ok(()) => Ok(()),
        // Detached, but a reader still holds a file: the folder is free and
        // the session ends when the reader lets go.
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::BUSY.raw_os_error()) => Ok(()),
        Err(e) => Err(format!("cannot unmount: {e}")),
    }
}

/// The `fuser` file system: each request becomes a task on the runtime
/// that asks [`FuseOps`] and replies.
struct FuseFs {
    ops: FuseOps,
    handle: Handle,
    uid: u32,
    gid: u32,
}

impl FuseFs {
    fn new(ops: FuseOps, handle: Handle) -> FuseFs {
        let (uid, gid) = ops.tree().owner();
        FuseFs {
            ops,
            handle,
            uid,
            gid,
        }
    }

    /// Runs `f` with the answers on the runtime. If the runtime is gone,
    /// the task never runs and the dropped reply answers `EIO`.
    fn spawn<F>(&self, f: impl FnOnce(FuseOps, u32, u32) -> F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        drop(self.handle.spawn(f(self.ops.clone(), self.uid, self.gid)));
    }
}

/// The attributes of `view`, owned by `uid` and `gid`.
fn attr(view: &View, uid: u32, gid: u32) -> FileAttr {
    FileAttr {
        ino: INodeNo(view.ino),
        size: view.size,
        blocks: view.blocks,
        atime: view.mtime,
        mtime: view.mtime,
        ctime: view.mtime,
        crtime: view.mtime,
        kind: if view.dir {
            FileType::Directory
        } else {
            FileType::RegularFile
        },
        perm: view.perm,
        nlink: view.nlink,
        uid,
        gid,
        rdev: 0,
        blksize: MAX_READ,
        flags: 0,
    }
}

/// The error a reply carries for the POSIX number `errno`.
fn error(errno: i32) -> Errno {
    Errno::from_i32(errno)
}

/// The error of every change.
fn rofs() -> Errno {
    error(fuse::read_only())
}

impl Filesystem for FuseFs {
    fn init(&mut self, _req: &Request, config: &mut KernelConfig) -> io::Result<()> {
        // Large reads: the kernel takes the largest it allows when these
        // are above it.
        let _ = config.set_max_readahead(MAX_READ);
        let _ = config.set_max_write(MAX_READ);
        Ok(())
    }

    fn destroy(&mut self) {
        self.ops.tree().stop();
    }

    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let name = name.as_bytes().to_vec();
        self.spawn(move |ops, uid, gid| async move {
            match ops.lookup(parent.0, &name).await {
                Ok(view) => reply.entry(&view.ttl, &attr(&view, uid, gid), Generation(0)),
                Err(e) => reply.error(error(e)),
            }
        });
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        self.spawn(move |ops, uid, gid| async move {
            match ops.getattr(ino.0).await {
                Ok(view) => reply.attr(&view.ttl, &attr(&view, uid, gid)),
                Err(e) => reply.error(error(e)),
            }
        });
    }

    fn open(
        &self,
        _req: &Request,
        ino: INodeNo,
        flags: OpenFlags,
        _kill_suid_gid: bool,
        reply: ReplyOpen,
    ) {
        self.spawn(move |ops, _, _| async move {
            match ops.open(ino.0, flags.0).await {
                // Stateless reads: the inode is all a read needs.
                Ok(()) => reply.opened(FileHandle(0), FopenFlags::empty()),
                Err(e) => reply.error(error(e)),
            }
        });
    }

    fn read(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyData,
    ) {
        self.spawn(move |ops, _, _| async move {
            match ops.read(ino.0, offset, size).await {
                Ok(data) => reply.data(&data),
                Err(e) => reply.error(error(e)),
            }
        });
    }

    fn flush(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _lock_owner: LockOwner,
        reply: ReplyEmpty,
    ) {
        // Nothing is written, so nothing to flush.
        reply.ok();
    }

    fn release(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        // Opened files are kept by the tree and closed when idle.
        reply.ok();
    }

    fn fsync(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _datasync: bool,
        reply: ReplyEmpty,
    ) {
        reply.ok();
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        self.spawn(move |ops, _, _| async move {
            match ops.readdir(ino.0, offset).await {
                Ok(entries) => {
                    for entry in entries {
                        let kind = if entry.dir {
                            FileType::Directory
                        } else {
                            FileType::RegularFile
                        };
                        let name = OsStr::from_bytes(&entry.name);
                        if reply.add(INodeNo(entry.ino), entry.next, kind, name) {
                            // Full: the kernel asks again from the last
                            // offset given.
                            break;
                        }
                    }
                    reply.ok();
                }
                Err(e) => reply.error(error(e)),
            }
        });
    }

    fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
        // No space to give: a read-only tree of other folders' files.
        reply.statfs(0, 0, 0, 0, 0, MAX_READ, 255, MAX_READ);
    }

    fn getxattr(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _name: &OsStr,
        _size: u32,
        reply: ReplyXattr,
    ) {
        // No extended attributes: ENOSYS stops the kernel asking.
        reply.error(Errno::ENOSYS);
    }

    fn listxattr(&self, _req: &Request, _ino: INodeNo, _size: u32, reply: ReplyXattr) {
        reply.error(Errno::ENOSYS);
    }

    fn access(&self, _req: &Request, _ino: INodeNo, _mask: fuser::AccessFlags, reply: ReplyEmpty) {
        // Everything is readable by whoever may use the mount; the kernel
        // refuses writes on the read-only mount itself.
        reply.ok();
    }

    // Every change is EROFS. The read-only mount stops most of them in the
    // kernel; these answer the rest.

    fn setattr(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _mode: Option<u32>,
        _uid: Option<u32>,
        _gid: Option<u32>,
        _size: Option<u64>,
        _atime: Option<fuser::TimeOrNow>,
        _mtime: Option<fuser::TimeOrNow>,
        _ctime: Option<SystemTime>,
        _fh: Option<FileHandle>,
        _crtime: Option<SystemTime>,
        _chgtime: Option<SystemTime>,
        _bkuptime: Option<SystemTime>,
        _flags: Option<fuser::BsdFileFlags>,
        _kill_suid_gid: bool,
        reply: ReplyAttr,
    ) {
        reply.error(rofs());
    }

    fn mknod(
        &self,
        _req: &Request,
        _parent: INodeNo,
        _name: &OsStr,
        _mode: u32,
        _umask: u32,
        _rdev: u32,
        _owner: fuser::Owner,
        reply: ReplyEntry,
    ) {
        reply.error(rofs());
    }

    fn mkdir(
        &self,
        _req: &Request,
        _parent: INodeNo,
        _name: &OsStr,
        _mode: u32,
        _umask: u32,
        _owner: fuser::Owner,
        reply: ReplyEntry,
    ) {
        reply.error(rofs());
    }

    fn unlink(&self, _req: &Request, _parent: INodeNo, _name: &OsStr, reply: ReplyEmpty) {
        reply.error(rofs());
    }

    fn rmdir(&self, _req: &Request, _parent: INodeNo, _name: &OsStr, reply: ReplyEmpty) {
        reply.error(rofs());
    }

    fn symlink(
        &self,
        _req: &Request,
        _parent: INodeNo,
        _link_name: &OsStr,
        _target: &Path,
        _owner: fuser::Owner,
        reply: ReplyEntry,
    ) {
        reply.error(rofs());
    }

    fn rename(
        &self,
        _req: &Request,
        _parent: INodeNo,
        _name: &OsStr,
        _newparent: INodeNo,
        _newname: &OsStr,
        _flags: fuser::RenameFlags,
        _owner: Option<fuser::Owner>,
        reply: ReplyEmpty,
    ) {
        reply.error(rofs());
    }

    fn link(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _newparent: INodeNo,
        _newname: &OsStr,
        reply: ReplyEntry,
    ) {
        reply.error(rofs());
    }

    fn write(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _offset: u64,
        _data: &[u8],
        _write_flags: fuser::WriteFlags,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyWrite,
    ) {
        reply.error(rofs());
    }

    fn create(
        &self,
        _req: &Request,
        _parent: INodeNo,
        _name: &OsStr,
        _mode: u32,
        _umask: u32,
        _flags: i32,
        _kill_suid_gid: bool,
        _owner: fuser::Owner,
        reply: fuser::ReplyCreate,
    ) {
        reply.error(rofs());
    }

    fn setxattr(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _name: &OsStr,
        _value: &[u8],
        _flags: i32,
        _position: u32,
        reply: ReplyEmpty,
    ) {
        reply.error(rofs());
    }

    fn removexattr(&self, _req: &Request, _ino: INodeNo, _name: &OsStr, reply: ReplyEmpty) {
        reply.error(rofs());
    }

    fn fallocate(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _offset: u64,
        _length: u64,
        _mode: i32,
        reply: ReplyEmpty,
    ) {
        reply.error(rofs());
    }

    fn copy_file_range(
        &self,
        _req: &Request,
        _ino_in: INodeNo,
        _fh_in: FileHandle,
        _offset_in: u64,
        _ino_out: INodeNo,
        _fh_out: FileHandle,
        _offset_out: u64,
        _len: u64,
        _flags: fuser::CopyFileRangeFlags,
        reply: ReplyWrite,
    ) {
        reply.error(rofs());
    }
}
