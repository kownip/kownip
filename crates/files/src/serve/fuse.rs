//! The FUSE file system's answers in plain types, over the shared export
//! tree ([`crate::core::tree::fs`]). The Linux backend (`crate::jobs::mount::linux`)
//! only moves these to and from `fuser`; this part runs and is tested on
//! every platform.
//!
//! - **Inodes are the tree's ids**, the NFS export's file ids: the root is
//!   inode 1 (`FUSE_ROOT_ID`), every other id has a tag in its top bits, so
//!   it is never 0, 1 or 2. An id is stable across restarts, so a path
//!   keeps its inode.
//! - **Folder listings** start with `.` and `..`; an entry's offset is
//!   where the next call resumes: 1 after `.`, 2 after `..`, then the
//!   child's id (a listing is ordered by id, as the NFS cookie is).
//! - **Errors** are POSIX numbers ([`crate::core::tree::fs::Error::errno`]);
//!   every change is `EROFS`.
//! - **Cache times:** file attributes [`FILE_TTL`], folder attributes and
//!   names [`DIR_TTL`], so a catalog change shows within a second.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::core::tree::fs::ids::{Id, ROOT};
use crate::core::tree::fs::{Attr, Error, Tree};

/// How long the kernel keeps a file's attributes.
pub const FILE_TTL: Duration = Duration::from_secs(60);
/// How long the kernel keeps a folder's attributes and a name in it.
pub const DIR_TTL: Duration = Duration::from_secs(1);
/// The largest read the kernel sends (`max_read`), and the block size the
/// files report, so readers ask in large pieces.
pub const MAX_READ: u32 = 1 << 20;

/// What an object shows (a `stat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    /// Its inode: the tree's id.
    pub ino: u64,
    /// Whether it is a folder.
    pub dir: bool,
    /// Its size in bytes.
    pub size: u64,
    /// Its size in 512-byte blocks.
    pub blocks: u64,
    /// Its permission bits: read-only for everyone.
    pub perm: u16,
    /// Its link count.
    pub nlink: u32,
    /// Its time.
    pub mtime: SystemTime,
    /// How long the kernel may keep it.
    pub ttl: Duration,
}

impl View {
    fn of(attr: Attr) -> View {
        let ms = attr.mtime.map_or(0, |t| t.0.max(0)) as u64;
        View {
            ino: attr.id,
            dir: attr.dir,
            size: attr.size,
            blocks: attr.size.div_ceil(512),
            perm: if attr.dir { 0o555 } else { 0o444 },
            nlink: if attr.dir { 2 } else { 1 },
            mtime: UNIX_EPOCH + Duration::from_millis(ms),
            ttl: if attr.dir { DIR_TTL } else { FILE_TTL },
        }
    }
}

/// One entry of a folder listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// Its inode.
    pub ino: u64,
    /// The offset to resume after it.
    pub next: u64,
    /// Whether it is a folder.
    pub dir: bool,
    /// Its name.
    pub name: Vec<u8>,
}

/// The answer to a change: the file system is read-only.
pub fn read_only() -> i32 {
    rustix::io::Errno::ROFS.raw_os_error()
}

/// The POSIX number of a tree error.
fn errno(error: Error) -> i32 {
    error.errno()
}

/// The file system's answers over one tree.
#[derive(Clone)]
pub struct FuseOps {
    tree: Tree,
}

impl FuseOps {
    /// Answers over `tree`.
    pub fn new(tree: Tree) -> FuseOps {
        FuseOps { tree }
    }

    /// The tree.
    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    /// The entry `name` in the folder `parent`.
    pub async fn lookup(&self, parent: u64, name: &[u8]) -> Result<View, i32> {
        let id = match name {
            b"." => {
                self.tree.listing(parent).await.map_err(errno)?;
                parent
            }
            b".." => self.tree.parent(parent).await.map_err(errno)?,
            _ => {
                return Ok(View::of(
                    self.tree.child(parent, name).await.map_err(errno)?.attr,
                ))
            }
        };
        self.getattr(id).await
    }

    /// What `ino` shows.
    pub async fn getattr(&self, ino: u64) -> Result<View, i32> {
        Ok(View::of(self.tree.getattr(ino).await.map_err(errno)?))
    }

    /// Whether `ino` may be opened with the open `flags`: a file, for
    /// reading.
    pub async fn open(&self, ino: u64, flags: i32) -> Result<(), i32> {
        if flags & O_ACCMODE != 0 {
            return Err(read_only());
        }
        let view = self.getattr(ino).await?;
        if view.dir {
            return Err(Error::IsDir.errno());
        }
        Ok(())
    }

    /// The entries of the folder `ino` from `offset` (0: from the start).
    pub async fn readdir(&self, ino: u64, offset: u64) -> Result<Vec<DirEntry>, i32> {
        let listing = self.tree.listing(ino).await.map_err(errno)?;
        let parent = self.tree.parent(ino).await.map_err(errno)?;
        let mut out = Vec::new();
        if offset < 1 {
            out.push(DirEntry {
                ino,
                next: 1,
                dir: true,
                name: b".".to_vec(),
            });
        }
        if offset < 2 {
            out.push(DirEntry {
                ino: parent,
                next: 2,
                dir: true,
                name: b"..".to_vec(),
            });
        }
        // Every child id is above 2 (see the module docs), so 0, 1 and 2
        // all start at the first child.
        out.extend(listing.after(offset).iter().map(|child| DirEntry {
            ino: child.id,
            next: child.id,
            dir: child.attr.dir,
            name: child.name.clone(),
        }));
        Ok(out)
    }

    /// Up to `size` bytes of `ino` from `offset`: all of them unless the
    /// file ends first (a short read is the end of the file to the kernel).
    pub async fn read(&self, ino: u64, offset: u64, size: u32) -> Result<Vec<u8>, i32> {
        let (data, _) = self
            .tree
            .read(ino, offset, size.min(MAX_READ))
            .await
            .map_err(errno)?;
        Ok(data)
    }
}

/// The access-mode bits of the open flags (`O_ACCMODE`; `O_RDONLY` is 0,
/// `O_WRONLY` 1, `O_RDWR` 2 on Linux and macOS): any of them set asks to
/// write.
const O_ACCMODE: i32 = 0o3;

/// The root's inode, which the kernel calls `FUSE_ROOT_ID`.
pub const ROOT_INO: Id = ROOT;

#[cfg(test)]
mod tests {
    use super::*;
    use moss_platform::timestamp::Timestamp;

    #[test]
    fn a_view_is_read_only_with_the_cache_time_of_its_kind() {
        let file = View::of(Attr {
            id: 7 | (1 << 62),
            dir: false,
            size: 1025,
            mtime: Some(Timestamp(1_700_000_000_250)),
        });
        assert_eq!(file.perm, 0o444);
        assert_eq!(file.nlink, 1);
        assert_eq!(file.blocks, 3);
        assert_eq!(file.ttl, FILE_TTL);
        assert_eq!(
            file.mtime,
            UNIX_EPOCH + Duration::from_millis(1_700_000_000_250)
        );
        let root = View::of(Attr {
            id: ROOT,
            dir: true,
            size: 0,
            mtime: None,
        });
        assert_eq!((root.ino, root.perm, root.nlink), (1, 0o555, 2));
        assert_eq!(root.ttl, DIR_TTL);
        assert_eq!(root.mtime, UNIX_EPOCH);
        assert_eq!(ROOT_INO, 1, "the kernel's FUSE_ROOT_ID");
    }

    #[test]
    fn changes_are_erofs() {
        assert_eq!(read_only(), 30, "EROFS on Linux and macOS");
    }
}
