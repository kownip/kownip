//! Other apps read the library: a media server that plays `.strm` files, a
//! WebDAV client, a local mount. They cannot sign in, so they use access
//! keys ([`keys`]) and see one shared tree of the catalog ([`tree`]); every
//! way in serves bytes through one byte server ([`bytes`]).
//!
//! - `/x/<key id>/<mac>/<file id>/<export name>` ([`mount`]) serves one file
//!   to the holder of a per-file URL ([`url_for`]).
//! - `GET/POST /api/v1/admin/access-keys` and `DELETE .../{id}` ([`http`])
//!   make, list and revoke keys.
//! - The `.strm` export ([`strm`]) writes one URL file per catalog file to a
//!   folder another media server reads; `POST
//!   /api/v1/admin/exports/strm/rebuild` runs it now.
//! - `/dav/library/` ([`dav`]) is the tree as a read-only WebDAV share,
//!   signed in with HTTP Basic (the password is a key's secret).
//! - [`fstree`] is the tree as a read-only file system, shown as the mount
//!   key's user sees it; the NFS export and the FUSE mount serve it.
//! - The NFS export ([`nfs`]) is that file system as a read-only NFSv3
//!   export on `127.0.0.1`, for a local mount.
//! - The library mount ([`localmount`]) mounts the tree at a folder of this
//!   computer and keeps it healthy: the NFS export on macOS, served
//!   in-process over FUSE on Linux.

pub mod bytes;
pub mod dav;
pub mod download;
pub mod fstree;
pub mod http;
pub mod keys;
pub mod localmount;
pub mod mount;
pub mod nfs;
pub mod strm;
pub mod tree;

pub use mount::Exports;

/// The path prefix of the per-file URLs.
pub const URL_PREFIX: &str = "/x/";

/// The per-file URL of `entry` for `key`:
/// `<base>/x/<key id>/<mac>/<file id>/<export name>`. `base` is the server's
/// public URL without a trailing slash (one is dropped). The URL lives as
/// long as the key and the file; the name segment is for the reading app and
/// is ignored when served.
pub fn url_for(key: &keys::Credential, entry: &tree::Entry, base: &str) -> String {
    format!(
        "{}{URL_PREFIX}{}/{}/{}/{}",
        base.trim_end_matches('/'),
        bytes::segment(&key.id),
        keys::mac(&key.key, &entry.file_id),
        bytes::segment(&entry.file_id),
        bytes::segment(entry.name()),
    )
}

#[cfg(test)]
mod tests;
