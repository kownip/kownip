//! The export tree ([`crate::export::fstree`]) as a read-only NFSv3 file
//! system ([`NFSFileSystem`]): a thin translation. The NFS `fileid` is the
//! tree's id; a handle is the tree's persistent handle
//! ([`fstree::ids::encode`]); a tree error is its NFS status. Every change
//! answers `NFS3ERR_ROFS`.

use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use nfsserve::nfs::{
    fattr3, fileid3, filename3, fsinfo3, ftype3, nfs_fh3, nfspath3, nfsstat3, nfstime3,
    post_op_attr, sattr3, specdata3, FSF_HOMOGENEOUS,
};
use nfsserve::vfs::{DirEntry, NFSFileSystem, ReadDirResult, VFSCapabilities};

use crate::export::fstree::ids::{self, Found, HandleError, Node, ROOT};
use crate::export::fstree::{self, Attr, Shared, Tree};
use moss_platform::timestamp::Timestamp;

pub use crate::export::fstree::{IDLE_CLOSE, MAX_OPEN};

/// The largest READ the client is told it may ask for.
pub const READ_MAX: u32 = 1 << 20;
/// The READ size the client is told is best.
pub const READ_PREF: u32 = 128 << 10;
/// The file system id every attribute carries: one export, one file system.
const FSID: u64 = 0x6b6f_776e_6970;

/// The read-only file system. Clones share everything.
#[derive(Clone)]
pub struct Fs {
    tree: Tree,
}

impl Fs {
    /// A file system over `shared`, owned by the moss process user.
    pub fn new(shared: Arc<Shared>) -> Fs {
        Fs {
            tree: Tree::new(shared),
        }
    }

    /// Cancels the reads under way and closes the opened files.
    pub fn stop(&self) {
        self.tree.stop();
    }

    /// Closes the opened files unused for [`IDLE_CLOSE`] at `now`.
    pub fn close_idle(&self, now: Instant) {
        self.tree.close_idle(now);
    }

    /// How many files are open (tests).
    #[cfg(test)]
    pub fn open_count(&self) -> usize {
        self.tree.open_count()
    }

    fn attr(&self, attr: Attr) -> fattr3 {
        let time = nfs_time(attr.mtime);
        let (uid, gid) = self.tree.owner();
        fattr3 {
            ftype: if attr.dir {
                ftype3::NF3DIR
            } else {
                ftype3::NF3REG
            },
            mode: if attr.dir { 0o555 } else { 0o444 },
            nlink: if attr.dir { 2 } else { 1 },
            uid,
            gid,
            size: attr.size,
            used: attr.size,
            rdev: specdata3::default(),
            fsid: FSID,
            fileid: attr.id,
            atime: time,
            mtime: time,
            ctime: time,
        }
    }
}

/// The NFS status of a tree error.
fn status(error: fstree::Error) -> nfsstat3 {
    match error {
        fstree::Error::NotFound => nfsstat3::NFS3ERR_NOENT,
        fstree::Error::Stale => nfsstat3::NFS3ERR_STALE,
        fstree::Error::NotDir => nfsstat3::NFS3ERR_NOTDIR,
        fstree::Error::IsDir => nfsstat3::NFS3ERR_ISDIR,
        fstree::Error::Io => nfsstat3::NFS3ERR_IO,
    }
}

#[async_trait]
impl NFSFileSystem for Fs {
    fn capabilities(&self) -> VFSCapabilities {
        VFSCapabilities::ReadOnly
    }

    fn root_dir(&self) -> fileid3 {
        ROOT
    }

    async fn lookup(&self, dirid: fileid3, filename: &filename3) -> Result<fileid3, nfsstat3> {
        let name: &[u8] = filename;
        match name {
            b"." => {
                self.tree.listing(dirid).await.map_err(status)?;
                Ok(dirid)
            }
            b".." => self.tree.parent(dirid).await.map_err(status),
            _ => Ok(self.tree.child(dirid, name).await.map_err(status)?.id),
        }
    }

    async fn getattr(&self, id: fileid3) -> Result<fattr3, nfsstat3> {
        Ok(self.attr(self.tree.getattr(id).await.map_err(status)?))
    }

    async fn read(
        &self,
        id: fileid3,
        offset: u64,
        count: u32,
    ) -> Result<(Vec<u8>, bool), nfsstat3> {
        self.tree.read(id, offset, count).await.map_err(status)
    }

    async fn readdir(
        &self,
        dirid: fileid3,
        start_after: fileid3,
        max_entries: usize,
    ) -> Result<ReadDirResult, nfsstat3> {
        let listing = self.tree.listing(dirid).await.map_err(status)?;
        let rest = listing.after(start_after);
        let taken = rest.len().min(max_entries);
        Ok(ReadDirResult {
            entries: rest[..taken]
                .iter()
                .map(|child| DirEntry {
                    fileid: child.id,
                    name: child.name.clone().into(),
                    attr: self.attr(child.attr),
                })
                .collect(),
            end: taken == rest.len(),
        })
    }

    async fn setattr(&self, _id: fileid3, _setattr: sattr3) -> Result<fattr3, nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn write(&self, _id: fileid3, _offset: u64, _data: &[u8]) -> Result<fattr3, nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn create(
        &self,
        _dirid: fileid3,
        _filename: &filename3,
        _attr: sattr3,
    ) -> Result<(fileid3, fattr3), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn create_exclusive(
        &self,
        _dirid: fileid3,
        _filename: &filename3,
    ) -> Result<fileid3, nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn mkdir(
        &self,
        _dirid: fileid3,
        _dirname: &filename3,
    ) -> Result<(fileid3, fattr3), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn remove(&self, _dirid: fileid3, _filename: &filename3) -> Result<(), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn rename(
        &self,
        _from_dirid: fileid3,
        _from_filename: &filename3,
        _to_dirid: fileid3,
        _to_filename: &filename3,
    ) -> Result<(), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn symlink(
        &self,
        _dirid: fileid3,
        _linkname: &filename3,
        _symlink: &nfspath3,
        _attr: &sattr3,
    ) -> Result<(fileid3, fattr3), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn readlink(&self, _id: fileid3) -> Result<nfspath3, nfsstat3> {
        // There are no links.
        Err(nfsstat3::NFS3ERR_INVAL)
    }

    async fn fsinfo(&self, root_fileid: fileid3) -> Result<fsinfo3, nfsstat3> {
        let obj_attributes = match self.getattr(root_fileid).await {
            Ok(attr) => post_op_attr::attributes(attr),
            Err(_) => post_op_attr::Void,
        };
        Ok(fsinfo3 {
            obj_attributes,
            rtmax: READ_MAX,
            rtpref: READ_PREF,
            rtmult: 4096,
            // Writes are refused; the sizes are the read ones so a client
            // that checks them sees sane values.
            wtmax: READ_MAX,
            wtpref: READ_PREF,
            wtmult: 4096,
            dtpref: READ_PREF,
            maxfilesize: i64::MAX as u64,
            time_delta: nfstime3 {
                seconds: 0,
                nseconds: 1_000_000,
            },
            // No links, no symlinks, no setting times: only one PATHCONF
            // for the whole tree.
            properties: FSF_HOMOGENEOUS,
        })
    }

    fn id_to_fh(&self, id: fileid3) -> nfs_fh3 {
        let data = match self.tree.ids().get(id) {
            Some(Found::Node(node)) => ids::encode(id, &node),
            Some(Found::Cold(library)) => ids::encode(id, &Node::folder(&library, "")),
            // Every id handed to the client came from the table; an unknown
            // one gets a handle without an owner, which is stale on use.
            None => ids::encode(id, &Node::Root),
        };
        nfs_fh3 { data }
    }

    fn fh_to_id(&self, handle: &nfs_fh3) -> Result<fileid3, nfsstat3> {
        ids::decode(&handle.data)
            .and_then(|decoded| self.tree.ids().resolve(decoded))
            .map_err(|e| match e {
                HandleError::Bad => nfsstat3::NFS3ERR_BADHANDLE,
                HandleError::Stale => nfsstat3::NFS3ERR_STALE,
            })
    }
}

/// A catalog time as NFS time; unset or before 1970 is 0.
fn nfs_time(at: Option<Timestamp>) -> nfstime3 {
    let ms = at.map_or(0, |t| t.0.max(0));
    nfstime3 {
        seconds: u32::try_from(ms / 1000).unwrap_or(u32::MAX),
        nseconds: ((ms % 1000) * 1_000_000) as u32,
    }
}
