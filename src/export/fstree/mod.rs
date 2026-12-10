//! The export tree as a read-only file system, for every server that shows
//! it as one: the NFS export ([`crate::export::nfs`]) and the Linux FUSE
//! mount ([`crate::export::localmount`]). A server only translates: its
//! names for objects are the [`ids`] of this tree (the NFS `fileid` and the
//! FUSE inode are the same number, the root is [`ids::ROOT`]), its
//! attributes are [`Attr`], its errors are [`Error`].
//!
//! The root lists the library folders the mount key's user may see; under
//! each are the folders of its files' export paths, then the files: the
//! same tree as `/dav/library/` and the `.strm` export
//! ([`crate::export::tree`]). Listing reads the catalog's rows under one
//! folder ([`tree::folder`]), never a marker or a source; attributes come
//! from the catalog (size, time), so a `stat` never opens a file either.
//!
//! A read goes through the byte server's reader path
//! ([`bytes::open`], [`bytes::read_at`]): the range asked, nothing more, on
//! a blocking thread, counted in the bytes-served counter. Opened files are
//! kept for the next read ([`MAX_OPEN`], closed after [`IDLE_CLOSE`]
//! unused). An on-demand file's source is checked (no network) before
//! every read, so a gone source answers [`Error::Io`] at once; a read that
//! waits on the network is bounded by the storage layer's read timeout and
//! cancelled when the tree stops ([`Tree::stop`]).
//!
//! There is nothing to change: a server answers every change with its
//! read-only error.
//!
//! What is read from the catalog is kept until something changes: the
//! tree, library access, a user, the key (see [`Shared::changed`]); then it
//! is read again on next use.

pub mod ids;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::catalog::{self, Store};
use crate::export::bytes::{self, OpenFailure, Opened};
use crate::export::keys::Keys;
use crate::export::tree;
use crate::playback::mediabytes::Counter;
use ids::{Found, Id, Ids, Node, ROOT};
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;
use moss_vodengine::storage::stream::{Marker, Opener};

/// How many opened files are kept for the next read.
pub const MAX_OPEN: usize = 32;
/// How long an opened file is kept unused.
pub const IDLE_CLOSE: Duration = Duration::from_secs(5 * 60);

/// Why the tree cannot answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The folder has no entry of that name.
    NotFound,
    /// The id names nothing (any more): the object is gone or hidden.
    Stale,
    /// A folder was asked of a file.
    NotDir,
    /// A file was asked of a folder.
    IsDir,
    /// The catalog or the file's bytes could not be read (logged).
    Io,
}

impl Error {
    /// The POSIX error number a file system call answers with.
    ///
    /// A stale id is `ESTALE`: the kernel then looks the path up again
    /// once, which finds a renamed file under its new id.
    pub fn errno(self) -> i32 {
        use rustix::io::Errno;
        match self {
            Error::NotFound => Errno::NOENT,
            Error::Stale => Errno::STALE,
            Error::NotDir => Errno::NOTDIR,
            Error::IsDir => Errno::ISDIR,
            Error::Io => Errno::IO,
        }
        .raw_os_error()
    }
}

/// What every instance of the tree shares with the export service: the
/// catalog, the mount key and the change count.
pub struct Shared {
    store: Arc<Store>,
    keys: Keys,
    access: Option<Arc<dyn identity::Access>>,
    counter: Arc<Counter>,
    opener: Option<Arc<dyn Opener>>,
    /// The id of the access key whose user's libraries are shown.
    key: RwLock<String>,
    /// Bumped by every change that can change what is shown.
    epoch: AtomicU64,
}

impl Shared {
    /// Over the catalog `store`, showing what the user of the access key
    /// `key` may see. `access` limits that (`None`: every library);
    /// `opener` opens on-demand files (`None`: no engine); read
    /// bytes are counted by `counter`.
    pub fn new(
        store: Arc<Store>,
        access: Option<Arc<dyn identity::Access>>,
        counter: Arc<Counter>,
        opener: Option<Arc<dyn Opener>>,
        key: &str,
    ) -> Shared {
        Shared {
            keys: Keys::new(store.db().clone()),
            store,
            access,
            counter,
            opener,
            key: RwLock::new(key.to_string()),
            epoch: AtomicU64::new(0),
        }
    }

    /// Something that can change the tree or who sees it changed: what is
    /// kept is read again on next use.
    pub fn changed(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Shows the libraries of the user of the access key `key` from now on.
    pub fn set_key(&self, key: &str) {
        *self.key.write().expect("tree key") = key.to_string();
        self.changed();
    }

    fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }
}

/// What a server shows of an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attr {
    /// Its id.
    pub id: Id,
    /// Whether it is a folder.
    pub dir: bool,
    /// Its size in bytes (0 for a folder).
    pub size: u64,
    /// Its time: a file's catalog time, a folder's newest file time; unset
    /// for an empty root.
    pub mtime: Option<Timestamp>,
}

/// One entry of a folder.
#[derive(Debug, Clone)]
pub struct Child {
    /// Its id.
    pub id: Id,
    /// Its name in the folder.
    pub name: Vec<u8>,
    /// What it shows.
    pub attr: Attr,
}

/// A folder's entries, by id (a listing cookie is an id), and its time.
pub struct Listing {
    /// The entries, by id.
    pub children: Vec<Child>,
    /// The newest time among them.
    pub newest: Option<Timestamp>,
}

impl Listing {
    /// The entries after the one with id `after` (`0` or less than every
    /// id: from the start).
    pub fn after(&self, after: Id) -> &[Child] {
        let start = self.children.partition_point(|child| child.id <= after);
        &self.children[start..]
    }
}

/// The libraries the key's user sees, as read at one epoch.
struct View {
    /// The visible libraries: `(id, folder name)`, by name.
    visible: Vec<(String, String)>,
    /// Every library's folder name, by id (names are made over every
    /// library, so a name means the same library whoever looks).
    names: HashMap<String, String>,
    /// The newest file time of each library.
    newest: HashMap<String, Timestamp>,
}

impl View {
    fn sees(&self, library: &str) -> bool {
        self.visible.iter().any(|(id, _)| id == library)
    }
}

/// What a read needs of a file.
struct FileInfo {
    id: String,
    root: String,
    rel: String,
    version: String,
    size: u64,
    mtime: Timestamp,
}

/// What is kept from the catalog, for one epoch.
#[derive(Default)]
struct Cache {
    epoch: u64,
    view: Option<Arc<View>>,
    listings: HashMap<Id, Arc<Listing>>,
    attrs: HashMap<Id, Attr>,
    files: HashMap<Id, Arc<FileInfo>>,
}

/// An opened file kept for the next read.
struct Slot {
    /// What it was opened from: a change of any reopens it.
    from: (String, String, String),
    opened: Arc<Opened>,
    marker: Option<Marker>,
    used: Instant,
}

/// The read-only tree. Clones share everything.
#[derive(Clone)]
pub struct Tree {
    inner: Arc<Inner>,
}

struct Inner {
    shared: Arc<Shared>,
    ids: Ids,
    cache: Mutex<Cache>,
    open: Mutex<HashMap<String, Slot>>,
    /// Per file id, the turn to open it (see [`Tree::opened`]).
    opening: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Cancels reads under way when the tree stops.
    cancel: CancellationToken,
    uid: u32,
    gid: u32,
}

impl Tree {
    /// A tree over `shared`, owned by the moss process user.
    pub fn new(shared: Arc<Shared>) -> Tree {
        Tree {
            inner: Arc::new(Inner {
                shared,
                ids: Ids::new(),
                cache: Mutex::new(Cache::default()),
                open: Mutex::new(HashMap::new()),
                opening: Mutex::new(HashMap::new()),
                cancel: CancellationToken::new(),
                uid: rustix::process::getuid().as_raw(),
                gid: rustix::process::getgid().as_raw(),
            }),
        }
    }

    /// The ids given out (a server's handles are made from them).
    pub fn ids(&self) -> &Ids {
        &self.inner.ids
    }

    /// The user and group every object belongs to: the moss process's.
    pub fn owner(&self) -> (u32, u32) {
        (self.inner.uid, self.inner.gid)
    }

    /// Cancels the reads under way and closes the opened files.
    pub fn stop(&self) {
        self.inner.cancel.cancel();
        self.inner.open.lock().expect("tree open").clear();
    }

    /// Closes the opened files unused for [`IDLE_CLOSE`] at `now`.
    pub fn close_idle(&self, now: Instant) {
        self.inner
            .open
            .lock()
            .expect("tree open")
            .retain(|_, slot| now.saturating_duration_since(slot.used) < IDLE_CLOSE);
    }

    /// How many files are open (tests).
    #[cfg(test)]
    pub fn open_count(&self) -> usize {
        self.inner.open.lock().expect("tree open").len()
    }

    /// Runs `f` on the cache after dropping what an older epoch kept.
    fn with_cache<T>(&self, f: impl FnOnce(&mut Cache) -> T) -> T {
        let epoch = self.inner.shared.epoch();
        let mut cache = self.inner.cache.lock().expect("tree cache");
        if cache.epoch != epoch {
            *cache = Cache {
                epoch,
                ..Cache::default()
            };
        }
        f(&mut cache)
    }

    /// Keeps what was read at `epoch`, unless something changed since.
    fn keep(&self, epoch: u64, f: impl FnOnce(&mut Cache)) {
        self.with_cache(|cache| {
            if cache.epoch == epoch {
                f(cache);
            }
        });
    }

    async fn view(&self) -> Result<Arc<View>, Error> {
        if let Some(view) = self.with_cache(|cache| cache.view.clone()) {
            return Ok(view);
        }
        let epoch = self.inner.shared.epoch();
        let shared = &self.inner.shared;
        let db = shared.store.db();
        let libraries = tree::libraries(db)
            .await
            .map_err(io("list the libraries"))?;
        let names = tree::library_folders(&libraries);
        let key = shared.key.read().expect("tree key").clone();
        let holder = if key.is_empty() {
            None
        } else {
            shared
                .keys
                .holder(&key)
                .await
                .map_err(io("read the mount key"))?
        };
        // No usable key (unset, unknown, revoked, its user disabled): an
        // empty root.
        let mut visible: Vec<(String, String)> = match &holder {
            None => Vec::new(),
            Some(holder) => {
                let sees = identity::visible(Some(&holder.user), shared.access.as_deref())
                    .await
                    .map_err(|e| {
                        tracing::error!(error = %e, "export tree: check library access");
                        Error::Io
                    })?;
                names
                    .iter()
                    .filter(|(id, _)| sees(id))
                    .map(|(id, name)| (id.clone(), name.clone()))
                    .collect()
            }
        };
        visible.sort_by(|a, b| a.1.cmp(&b.1));
        let newest = tree::newest(db).await.map_err(io("read the file times"))?;
        let view = Arc::new(View {
            visible,
            names,
            newest,
        });
        self.keep(epoch, |cache| cache.view = Some(Arc::clone(&view)));
        Ok(view)
    }

    /// What `id` names. A folder known only from a handle is found by
    /// listing its library's folders; one that is not there (any more) is
    /// stale.
    pub async fn node(&self, id: Id) -> Result<Node, Error> {
        match self.inner.ids.get(id) {
            Some(Found::Node(node)) => Ok(node),
            Some(Found::Cold(library)) => {
                let dirs = tree::dirs(self.inner.shared.store.db(), &library)
                    .await
                    .map_err(io("list the library's folders"))?;
                self.inner.ids.id(&Node::folder(&library, ""));
                for dir in &dirs {
                    self.inner.ids.id(&Node::folder(&library, dir));
                }
                match self.inner.ids.get(id) {
                    Some(Found::Node(node)) => Ok(node),
                    _ => {
                        self.inner.ids.forget_cold(id);
                        Err(Error::Stale)
                    }
                }
            }
            None => Err(Error::Stale),
        }
    }

    /// The folder above `dirid` (the root's is the root).
    pub async fn parent(&self, dirid: Id) -> Result<Id, Error> {
        match self.node(dirid).await? {
            Node::Root => Ok(ROOT),
            Node::File(_) => Err(Error::NotDir),
            Node::Folder { library, dir } => Ok(match dir.rsplit_once('/') {
                Some((parent, _)) => self.inner.ids.id(&Node::folder(&library, parent)),
                None if dir.is_empty() => ROOT,
                None => self.inner.ids.id(&Node::folder(&library, "")),
            }),
        }
    }

    /// The entry `name` of the folder `dirid` (`.` and `..` are not
    /// entries; a server that has them answers them with [`Tree::parent`]).
    pub async fn child(&self, dirid: Id, name: &[u8]) -> Result<Child, Error> {
        self.listing(dirid)
            .await?
            .children
            .iter()
            .find(|child| child.name == name)
            .cloned()
            .ok_or(Error::NotFound)
    }

    /// The entries of the folder `dirid`.
    pub async fn listing(&self, dirid: Id) -> Result<Arc<Listing>, Error> {
        if let Some(listing) = self.with_cache(|cache| cache.listings.get(&dirid).cloned()) {
            return Ok(listing);
        }
        let epoch = self.inner.shared.epoch();
        let view = self.view().await?;
        let ids = &self.inner.ids;
        let mut listing =
            match self.node(dirid).await? {
                Node::File(_) => return Err(Error::NotDir),
                Node::Root => {
                    let children = view
                        .visible
                        .iter()
                        .map(|(library, name)| {
                            let id = ids.id(&Node::folder(library, ""));
                            Child {
                                id,
                                name: name.as_bytes().to_vec(),
                                attr: folder(id, view.newest.get(library).copied()),
                            }
                        })
                        .collect();
                    let newest = view
                        .visible
                        .iter()
                        .filter_map(|(library, _)| view.newest.get(library).copied())
                        .max();
                    Listing { children, newest }
                }
                Node::Folder { library, dir } => {
                    if !view.sees(&library) {
                        return Err(Error::Stale);
                    }
                    let rows = tree::folder(self.inner.shared.store.db(), &library, &dir)
                        .await
                        .map_err(io("list a folder"))?;
                    // A folder exists while a file is under it; the library
                    // folder always.
                    if !dir.is_empty() && rows.is_empty() {
                        return Err(Error::Stale);
                    }
                    let mut children: Vec<Child> = rows
                        .folders
                        .iter()
                        .map(|(name, newest)| {
                            let sub = if dir.is_empty() {
                                name.clone()
                            } else {
                                format!("{dir}/{name}")
                            };
                            let id = ids.id(&Node::folder(&library, &sub));
                            Child {
                                id,
                                name: name.as_bytes().to_vec(),
                                attr: folder(id, Some(*newest)),
                            }
                        })
                        .collect();
                    children.extend(tree::entries_in(&view.names, &rows.files).iter().map(
                        |entry| {
                            let id = ids.id(&Node::File(entry.file_id.clone()));
                            Child {
                                id,
                                name: entry.name().as_bytes().to_vec(),
                                attr: Attr {
                                    id,
                                    dir: false,
                                    size: entry.size,
                                    mtime: Some(entry.modified),
                                },
                            }
                        },
                    ));
                    let newest = children.iter().filter_map(|child| child.attr.mtime).max();
                    Listing { children, newest }
                }
            };
        listing.children.sort_by_key(|child| child.id);
        let listing = Arc::new(listing);
        self.keep(epoch, |cache| {
            for child in &listing.children {
                cache.attrs.insert(child.id, child.attr);
            }
            cache.listings.insert(dirid, Arc::clone(&listing));
        });
        Ok(listing)
    }

    /// What `id` shows.
    pub async fn getattr(&self, id: Id) -> Result<Attr, Error> {
        if let Some(attr) = self.with_cache(|cache| cache.attrs.get(&id).copied()) {
            return Ok(attr);
        }
        match self.node(id).await? {
            Node::File(_) => {
                let info = self.file(id).await?;
                Ok(Attr {
                    id,
                    dir: false,
                    size: info.size,
                    mtime: Some(info.mtime),
                })
            }
            Node::Root | Node::Folder { .. } => {
                let epoch = self.inner.shared.epoch();
                let listing = self.listing(id).await?;
                let attr = folder(id, listing.newest);
                self.keep(epoch, |cache| {
                    cache.attrs.insert(id, attr);
                });
                Ok(attr)
            }
        }
    }

    /// Up to `count` bytes of the file `id` from `offset`, and whether they
    /// reach its end. A failed read is [`Error::Io`] and the file is opened
    /// again on the next read.
    pub async fn read(&self, id: Id, offset: u64, count: u32) -> Result<(Vec<u8>, bool), Error> {
        let info = self.file(id).await?;
        if offset >= info.size || count == 0 {
            return Ok((Vec::new(), offset >= info.size));
        }
        let opened = self.opened(&info).await?;
        // The catalog's size is what the client was told; never read past
        // the file as it is now.
        let end = info.size.min(opened.size());
        if offset >= end {
            return Ok((Vec::new(), true));
        }
        let want = (end - offset).min(u64::from(count)) as usize;
        match bytes::read_at(opened, offset, want, self.inner.cancel.child_token()).await {
            Ok(data) => {
                self.inner.shared.counter.add(data.len() as u64);
                let eof = offset + data.len() as u64 >= end;
                Ok((data, eof))
            }
            Err(message) => {
                tracing::warn!(error = %message, file_id = %info.id, offset, "export tree: read");
                // A failed read may have left the file unusable: open it
                // again next time.
                self.inner.open.lock().expect("tree open").remove(&info.id);
                Err(Error::Io)
            }
        }
    }

    /// What a read needs of the file `id`; stale when it is gone or hidden.
    async fn file(&self, id: Id) -> Result<Arc<FileInfo>, Error> {
        if let Some(info) = self.with_cache(|cache| cache.files.get(&id).cloned()) {
            return Ok(info);
        }
        let epoch = self.inner.shared.epoch();
        let file_id = match self.node(id).await? {
            Node::File(file_id) => file_id,
            // A folder of a library the key's user may not see is stale, as
            // its attributes and listing are: the id names nothing.
            Node::Folder { library, .. } if !self.view().await?.sees(&library) => {
                return Err(Error::Stale)
            }
            Node::Root | Node::Folder { .. } => return Err(Error::IsDir),
        };
        let store = &self.inner.shared.store;
        let file = match store.get_video_file(&file_id).await {
            Ok(file) if !file.removed() => file,
            Ok(_) | Err(catalog::Error::NotFound) => return Err(Error::Stale),
            Err(e) => {
                tracing::error!(error = %e, "export tree: look the file up");
                return Err(Error::Io);
            }
        };
        if !self.view().await?.sees(&file.library_id) {
            return Err(Error::Stale);
        }
        let library = match store.get_library(&file.library_id).await {
            Ok(library) => library,
            Err(catalog::Error::NotFound) => return Err(Error::Stale),
            Err(e) => {
                tracing::error!(error = %e, "export tree: look the library up");
                return Err(Error::Io);
            }
        };
        let info = Arc::new(FileInfo {
            id: file.id.clone(),
            root: library.root_path,
            rel: file.rel_path.clone(),
            version: file.version.clone(),
            size: file.size.max(0) as u64,
            mtime: file.mtime,
        });
        let attr = Attr {
            id,
            dir: false,
            size: info.size,
            mtime: Some(info.mtime),
        };
        self.keep(epoch, |cache| {
            cache.files.insert(id, Arc::clone(&info));
            cache.attrs.insert(id, attr);
        });
        Ok(info)
    }

    /// The opened file for `info`: the kept one, its source checked again
    /// when it is on demand, else a new one through the byte server.
    ///
    /// A file is opened by one read at a time: a client's read-ahead sends
    /// several reads of a file at once, and each would otherwise open it
    /// (for an on-demand file, a new stream from the source each time).
    async fn opened(&self, info: &FileInfo) -> Result<Arc<Opened>, Error> {
        let from = (info.version.clone(), info.root.clone(), info.rel.clone());
        if let Some(opened) = self.kept(info, &from).await? {
            return Ok(opened);
        }
        let gate = Arc::clone(
            self.inner
                .opening
                .lock()
                .expect("tree opening")
                .entry(info.id.clone())
                .or_default(),
        );
        let turn = gate.lock().await;
        let opened = match self.kept(info, &from).await {
            Ok(Some(opened)) => Ok(opened),
            Ok(None) => self.open(info, from).await,
            Err(e) => Err(e),
        };
        drop(turn);
        let mut opening = self.inner.opening.lock().expect("tree opening");
        // The map's and this read's: no other read waits for this file.
        if Arc::strong_count(&gate) == 2 {
            opening.remove(&info.id);
        }
        opened
    }

    /// The kept opened file for `info` opened `from` its version and path,
    /// if any; an on-demand file's source is checked first.
    async fn kept(
        &self,
        info: &FileInfo,
        from: &(String, String, String),
    ) -> Result<Option<Arc<Opened>>, Error> {
        let kept = {
            let mut open = self.inner.open.lock().expect("tree open");
            match open.get_mut(&info.id) {
                Some(slot) if slot.from == *from => {
                    slot.used = Instant::now();
                    Some((Arc::clone(&slot.opened), slot.marker.clone()))
                }
                _ => None,
            }
        };
        let Some((opened, marker)) = kept else {
            return Ok(None);
        };
        if let Some(marker) = &marker {
            let opener = self.inner.shared.opener.as_ref();
            if let Err(unavailable) = bytes::check_source(marker, opener).await {
                tracing::debug!(reason = unavailable.reason(), file_id = %info.id, "export tree: source unavailable");
                self.inner.open.lock().expect("tree open").remove(&info.id);
                return Err(Error::Io);
            }
        }
        Ok(Some(opened))
    }

    /// Opens `info` through the byte server and keeps it.
    async fn open(
        &self,
        info: &FileInfo,
        from: (String, String, String),
    ) -> Result<Arc<Opened>, Error> {
        let opener = self.inner.shared.opener.clone();
        let (described, opened) = match bytes::open(&info.id, &info.root, &info.rel, opener).await {
            Ok(opened) => opened,
            Err(OpenFailure::NotFound) => return Err(Error::Stale),
            Err(OpenFailure::Unavailable(unavailable)) => {
                tracing::debug!(reason = unavailable.reason(), file_id = %info.id, "export tree: source unavailable");
                return Err(Error::Io);
            }
            Err(OpenFailure::Failed(message)) => {
                tracing::error!(error = %message, file_id = %info.id, "export tree: open the file");
                return Err(Error::Io);
            }
        };
        let mut open = self.inner.open.lock().expect("tree open");
        if open.len() >= MAX_OPEN && !open.contains_key(&info.id) {
            let oldest = open
                .iter()
                .min_by_key(|(_, slot)| slot.used)
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                open.remove(&oldest);
            }
        }
        open.insert(
            info.id.clone(),
            Slot {
                from,
                opened: Arc::clone(&opened),
                marker: described.marker,
                used: Instant::now(),
            },
        );
        Ok(opened)
    }
}

/// A folder's attributes.
fn folder(id: Id, mtime: Option<Timestamp>) -> Attr {
    Attr {
        id,
        dir: true,
        size: 0,
        mtime,
    }
}

/// [`Error::Io`] for a catalog error, logged with `what`.
fn io(what: &'static str) -> impl Fn(moss_platform::db::Error) -> Error {
    move |e| {
        tracing::error!(error = %e, "export tree: {what}");
        Error::Io
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_their_errno() {
        use rustix::io::Errno;
        let cases = [
            (Error::NotFound, Errno::NOENT),
            (Error::Stale, Errno::STALE),
            (Error::NotDir, Errno::NOTDIR),
            (Error::IsDir, Errno::ISDIR),
            (Error::Io, Errno::IO),
        ];
        for (error, errno) in cases {
            assert_eq!(error.errno(), errno.raw_os_error(), "{error:?}");
        }
    }

    #[test]
    fn a_listing_pages_by_id() {
        let child = |id| Child {
            id,
            name: vec![b'x'],
            attr: folder(id, None),
        };
        let listing = Listing {
            children: vec![child(10), child(20), child(30)],
            newest: None,
        };
        assert_eq!(listing.after(0).len(), 3);
        assert_eq!(listing.after(10)[0].id, 20);
        assert_eq!(listing.after(25)[0].id, 30);
        assert!(listing.after(30).is_empty());
    }
}
