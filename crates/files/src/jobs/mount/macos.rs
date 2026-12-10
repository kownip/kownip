//! The macOS backend: `mount_nfs` and `umount`, with the mount table read
//! through `statfs(2)`.
//!
//! The mount options are the ones X4a measured: NFSv3 over TCP on one port
//! (the export serves the mount protocol on its own port), a soft read-only
//! mount without locks, 128 KiB reads, file attributes cached 60 to 120 s
//! and folder attributes 1 s (so a change in the catalog shows within a
//! second or two). `deadtimeout` is [`DEADTIMEOUT`]; see its docs.

use std::ffi::c_char;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;

use super::blocking::Blocking;
use super::{Found, MountBackend, Needs, Target};

/// `mount_nfs`.
const MOUNT_NFS: &str = "/sbin/mount_nfs";
/// `umount`.
const UMOUNT: &str = "/sbin/umount";

/// The seconds a soft mount may go unanswered before macOS unmounts it on
/// its own (`deadtimeout`): `0`, never. A mount that macOS drops leaves an
/// empty folder behind, and an app that reads the folder then (Plex,
/// Sonarr) sees the whole library gone and may act on it. A mount that
/// stays returns errors instead (soft: a call fails after its retries),
/// which these apps treat as a read failure. The supervisor's own check
/// finds the dead mount within [`super::CHECK_EVERY`] plus
/// [`super::CHECK_TIMEOUT`] and remounts it; macOS's timer would only race
/// it.
pub const DEADTIMEOUT: u32 = 0;

/// The `mount_nfs -o` options for a mount on `port` with `deadtimeout`.
pub fn options(port: u16, deadtimeout: u32) -> String {
    format!(
        "vers=3,tcp,port={port},mountport={port},soft,rdonly,nolocks,rsize=131072,\
         acregmin=60,acregmax=120,acdirmin=1,acdirmax=1,deadtimeout={deadtimeout}"
    )
}

/// What a kownip mount is mounted from.
const SOURCES: &[&str] = &["localhost:/", "127.0.0.1:/"];
/// What `mount_nfs` is given.
const SOURCE: &str = "localhost:/";

/// The macOS backend.
pub struct MacOs {
    deadtimeout: u32,
    /// The `statfs` calls and folder reads, bounded (a hung mount).
    blocking: Blocking,
}

impl Default for MacOs {
    fn default() -> MacOs {
        MacOs::with_deadtimeout(DEADTIMEOUT)
    }
}

impl MacOs {
    /// A backend that mounts with `deadtimeout` (tests compare values).
    pub fn with_deadtimeout(deadtimeout: u32) -> MacOs {
        MacOs {
            deadtimeout,
            blocking: Blocking::default(),
        }
    }
}

/// `name` as a string, up to its first NUL.
fn text(name: &[c_char]) -> String {
    let bytes: Vec<u8> = name
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| c.to_ne_bytes()[0])
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// What `statfs` says is mounted at `path`, on this thread.
pub(crate) fn probe_blocking(path: &Path) -> Found {
    let fs = match rustix::fs::statfs(path) {
        Ok(fs) => fs,
        Err(rustix::io::Errno::NOENT) => return Found::Nothing,
        Err(e) => return Found::Unanswered(e.to_string()),
    };
    if Path::new(&text(&fs.f_mntonname)) != path {
        // The folder is on the file system above it: nothing is mounted at
        // the folder itself.
        return Found::Nothing;
    }
    let kind = text(&fs.f_fstypename);
    let from = text(&fs.f_mntfromname);
    if kind == "nfs" && SOURCES.contains(&from.as_str()) {
        return Found::Kownip { owner: fs.f_owner };
    }
    Found::Other(format!("{kind} from {from}"))
}

/// Runs `program` with `args` for at most `limit`; `Err` with its message when
/// it fails or runs out of time. The command is killed when the future is
/// dropped.
async fn run(program: &str, args: &[&str], limit: Duration) -> Result<(), String> {
    let out = tokio::time::timeout(
        limit,
        tokio::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| format!("{program} timed out after {} s", limit.as_secs()))?
    .map_err(|e| format!("cannot run {program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let message = stderr.trim();
    Err(if message.is_empty() {
        format!("{program} failed ({})", out.status)
    } else {
        message.to_string()
    })
}

#[async_trait]
impl MountBackend for MacOs {
    fn unsupported(&self) -> Option<String> {
        None
    }

    fn needs(&self) -> Needs {
        Needs {
            export: true,
            key: true,
            own_folder: true,
        }
    }

    fn unmount_advice(&self) -> &'static str {
        "unmount it (umount -f) and try again"
    }

    async fn probe(&self, path: &Path) -> Found {
        let path = path.to_path_buf();
        match self.blocking.run(move || probe_blocking(&path)).await {
            Ok(found) => found,
            Err(why) => Found::Unanswered(why),
        }
    }

    async fn mount(&self, target: &Target) -> Result<(), String> {
        let port = target
            .port
            .ok_or("the NFS export does not listen, so there is nothing to mount")?;
        let options = options(port, self.deadtimeout);
        let path = target.path.to_string_lossy();
        run(
            MOUNT_NFS,
            &["-o", &options, SOURCE, &path],
            super::COMMAND_TIMEOUT,
        )
        .await
    }

    async fn unmount(&self, path: &Path, force: bool) -> Result<(), String> {
        let path = path.to_string_lossy();
        let args: &[&str] = if force { &["-f", &path] } else { &[&path] };
        match run(UMOUNT, args, super::UNMOUNT_COMMAND_TIMEOUT).await {
            Ok(()) => Ok(()),
            // Nothing (left) to unmount.
            Err(why) if why.contains("not currently mounted") => Ok(()),
            Err(why) if why.contains("No such file or directory") => Ok(()),
            Err(why) => Err(why),
        }
    }

    async fn check(&self, target: &Target) -> Result<(), String> {
        let path = target.path.clone();
        self.blocking
            .run(move || {
                match probe_blocking(&path) {
                    Found::Kownip { .. } => {}
                    Found::Nothing => return Err("the folder is not mounted".to_string()),
                    Found::Other(what) => return Err(format!("something else is mounted: {what}")),
                    Found::Unanswered(why) => return Err(why),
                }
                // Folder attributes are cached for 1 s, so this asks the export.
                let mut entries = std::fs::read_dir(&path).map_err(|e| e.to_string())?;
                match entries.next() {
                    Some(Err(e)) => Err(e.to_string()),
                    _ => Ok(()),
                }
            })
            .await?
    }
}
