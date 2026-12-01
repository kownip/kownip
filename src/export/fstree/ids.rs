//! Ids of the export tree, and handles that survive a restart.
//!
//! Every server of the tree names an object by one 64-bit id: the NFS
//! `fileid` and the FUSE inode are the same number. NFSv3 also names an
//! object by an opaque handle (up to 64 bytes); a client keeps both across
//! server restarts, so both must mean the same object afterwards, or a
//! mounted client sees "stale file handle" after every restart. (A FUSE
//! mount ends with the process, so FUSE uses the ids only.) The catalog has no numeric id to reuse (file and
//! library ids are UUID text), and a folder is not stored at all: it exists
//! while a file is under it.
//!
//! So an id is a hash of what names the object for good:
//!
//! - a file: its catalog file id (`"f\0" + id`), which never changes while
//!   the catalog row lives, through renames and moves;
//! - a folder: its library id and its `rel_path` folder
//!   (`"d\0" + library + "\0" + dir`, `dir` `""` for the library folder);
//!   not its shown name, which changes when a library is renamed or two
//!   libraries get the same name;
//! - the root: `1`.
//!
//! The id is the first 62 bits of the SHA-256 of that text, under a 2-bit
//! tag (file or folder), so ids of the two kinds never meet and never equal
//! the root or `0` (which NFS clients treat as "no id"). Two objects of one
//! kind share a 62-bit hash with probability about `n² / 2^63` (for a
//! million objects, about one in ten million). A collision is still
//! handled: the second object probes salted hashes (`text + "\0" + k`,
//! `k = 1, 2, ...`) until one is free in this run.
//!
//! The handle is `[version][fileid, 8 bytes LE][owner]`: the owner is the
//! catalog file id of a file and the library id of a folder (the root has
//! none). After a restart the table is empty; a handle is decoded to its
//! id and owner and the id is taken back for it, so the client's handles
//! keep working. A folder's handle cannot hold its path (it may be longer
//! than a handle), so the first use of a folder handle after a restart
//! lists the library's folders once to find which one has the id. If the
//! id now belongs to another object (a collision resolved the other way
//! this run) or the object is gone, the handle is stale and the client
//! looks the name up again.

use std::collections::HashMap;
use std::sync::Mutex;

use sha2::{Digest, Sha256};

/// An id of the tree.
pub type Id = u64;

/// The root folder's id (also the FUSE root inode).
pub const ROOT: Id = 1;

/// The tag bits of a file id.
const FILE_TAG: u64 = 0b01 << 62;
/// The tag bits of a folder id.
const FOLDER_TAG: u64 = 0b10 << 62;
/// The hash bits under the tag.
const HASH_MASK: u64 = (1 << 62) - 1;

/// The handle format; a handle of another version is refused.
const VERSION: u8 = 1;
/// The longest handle: the NFSv3 limit.
pub const MAX_HANDLE: usize = 64;
/// The bytes before the owner: the version and the id.
const HEAD: usize = 9;

/// What an id names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    /// The root: one folder per visible library.
    Root,
    /// A catalog file, by its id.
    File(String),
    /// A folder of a library: `dir` is the `rel_path` folder, `""` for the
    /// library folder itself.
    Folder {
        /// The library id.
        library: String,
        /// The folder under the library root, `/`-separated.
        dir: String,
    },
}

impl Node {
    /// The folder `dir` of `library`.
    pub fn folder(library: &str, dir: &str) -> Node {
        Node::Folder {
            library: library.to_string(),
            dir: dir.to_string(),
        }
    }

    /// The text the id hashes, and the tag it goes under.
    fn seed(&self) -> Option<(Vec<u8>, u64)> {
        match self {
            Node::Root => None,
            Node::File(id) => Some(([b"f\0", id.as_bytes()].concat(), FILE_TAG)),
            Node::Folder { library, dir } => Some((
                [b"d\0", library.as_bytes(), b"\0", dir.as_bytes()].concat(),
                FOLDER_TAG,
            )),
        }
    }

    /// The id the handle names besides the fileid: the file id or the
    /// library id.
    fn owner(&self) -> &str {
        match self {
            Node::Root => "",
            Node::File(id) => id,
            Node::Folder { library, .. } => library,
        }
    }
}

/// The `k`th candidate id of `node` (`k` 0 is the plain hash).
pub fn candidate(node: &Node, k: u32) -> Id {
    let Some((mut seed, tag)) = node.seed() else {
        return ROOT;
    };
    if k > 0 {
        seed.extend_from_slice(format!("\0{k}").as_bytes());
    }
    let digest = Sha256::digest(&seed);
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    tag | (u64::from_be_bytes(first) & HASH_MASK)
}

/// What a decoded handle names before the table is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded {
    /// The root.
    Root,
    /// A file: its id in the handle and its catalog file id, when the
    /// handle holds it.
    File(Id, Option<String>),
    /// A folder: its id and its library id, when the handle holds it.
    Folder(Id, Option<String>),
}

/// Why a handle names nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleError {
    /// Not a handle [`encode`] made.
    Bad,
    /// It named an object this run does not have under its id.
    Stale,
}

/// The handle of `id` for `node`. An owner too long for a handle is left
/// out: the handle then works while the process runs and is stale after a
/// restart.
pub fn encode(id: Id, node: &Node) -> Vec<u8> {
    let mut data = Vec::with_capacity(MAX_HANDLE);
    data.push(VERSION);
    data.extend_from_slice(&id.to_le_bytes());
    let owner = node.owner().as_bytes();
    if HEAD + owner.len() <= MAX_HANDLE {
        data.extend_from_slice(owner);
    }
    data
}

/// Reads a handle [`encode`] made.
pub fn decode(data: &[u8]) -> Result<Decoded, HandleError> {
    if data.len() < HEAD || data.len() > MAX_HANDLE || data[0] != VERSION {
        return Err(HandleError::Bad);
    }
    let mut id = [0u8; 8];
    id.copy_from_slice(&data[1..HEAD]);
    let id = u64::from_le_bytes(id);
    let owner = match std::str::from_utf8(&data[HEAD..]) {
        Ok("") => None,
        Ok(owner) => Some(owner.to_string()),
        Err(_) => return Err(HandleError::Bad),
    };
    match (id, id & !HASH_MASK) {
        (ROOT, _) if owner.is_none() => Ok(Decoded::Root),
        (_, FILE_TAG) => Ok(Decoded::File(id, owner)),
        (_, FOLDER_TAG) => Ok(Decoded::Folder(id, owner)),
        _ => Err(HandleError::Bad),
    }
}

/// The ids given out in this run, both ways, and the folder ids known only
/// from a handle (their path is found on first use).
#[derive(Default)]
pub struct Ids {
    inner: Mutex<Table>,
}

#[derive(Default)]
struct Table {
    nodes: HashMap<Id, Node>,
    ids: HashMap<Node, Id>,
    /// Folder ids from handles, by id: the library they are in.
    cold: HashMap<Id, String>,
}

impl Table {
    fn put(&mut self, id: Id, node: Node) {
        self.cold.remove(&id);
        self.ids.insert(node.clone(), id);
        self.nodes.insert(id, node);
    }
}

/// What an id names in this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// A known object.
    Node(Node),
    /// A folder of this library whose path is not known yet.
    Cold(String),
}

impl Ids {
    /// An empty table: the root only.
    pub fn new() -> Ids {
        let ids = Ids::default();
        ids.inner.lock().expect("tree ids").put(ROOT, Node::Root);
        ids
    }

    /// The id of `node`, given out now if it has none: the first candidate
    /// that is free or already its own.
    pub fn id(&self, node: &Node) -> Id {
        let mut table = self.inner.lock().expect("tree ids");
        if let Some(id) = table.ids.get(node) {
            return *id;
        }
        let mut k = 0;
        loop {
            let id = candidate(node, k);
            let free = match table.nodes.get(&id) {
                None => match (table.cold.get(&id), node) {
                    // A folder handle's id waits for its folder; another
                    // library's folder must not take it.
                    (Some(library), Node::Folder { library: own, .. }) => library == own,
                    (Some(_), _) => false,
                    (None, _) => true,
                },
                Some(_) => false,
            };
            if free {
                table.put(id, node.clone());
                return id;
            }
            k += 1;
        }
    }

    /// What `id` names, if anything this run.
    pub fn get(&self, id: Id) -> Option<Found> {
        let table = self.inner.lock().expect("tree ids");
        if let Some(node) = table.nodes.get(&id) {
            return Some(Found::Node(node.clone()));
        }
        table
            .cold
            .get(&id)
            .map(|library| Found::Cold(library.clone()))
    }

    /// The id of a decoded handle, taken back for its object when the id is
    /// free; stale when the id now names another object or the handle does
    /// not say what it names.
    pub fn resolve(&self, decoded: Decoded) -> Result<Id, HandleError> {
        let mut table = self.inner.lock().expect("tree ids");
        match decoded {
            Decoded::Root => Ok(ROOT),
            Decoded::File(id, owner) => match (table.nodes.get(&id), owner) {
                (Some(Node::File(known)), Some(owner)) if *known == owner => Ok(id),
                (Some(Node::File(_)), None) => Ok(id),
                (Some(_), _) => Err(HandleError::Stale),
                (None, Some(owner)) => {
                    let node = Node::File(owner);
                    if table.ids.contains_key(&node) || table.cold.contains_key(&id) {
                        // The file has another id this run.
                        return Err(HandleError::Stale);
                    }
                    table.put(id, node);
                    Ok(id)
                }
                (None, None) => Err(HandleError::Stale),
            },
            Decoded::Folder(id, owner) => match (table.nodes.get(&id), owner) {
                (Some(Node::Folder { library, .. }), Some(owner)) if *library == owner => Ok(id),
                (Some(Node::Folder { .. }), None) => Ok(id),
                (Some(_), _) => Err(HandleError::Stale),
                (None, Some(owner)) => match table.cold.get(&id) {
                    Some(library) if *library != owner => Err(HandleError::Stale),
                    _ => {
                        table.cold.insert(id, owner);
                        Ok(id)
                    }
                },
                (None, None) => Err(HandleError::Stale),
            },
        }
    }

    /// Forgets a cold folder id that no folder of its library has.
    pub fn forget_cold(&self, id: Id) {
        self.inner.lock().expect("tree ids").cold.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_tagged_and_never_root_or_zero() {
        let file = Node::File("7f0c2d8e-1111-4222-8333-444455556666".into());
        let folder = Node::folder("lib-1", "Show/Season 1");
        let a = candidate(&file, 0);
        assert_eq!(a, candidate(&file, 0));
        assert_eq!(a & !HASH_MASK, FILE_TAG);
        assert_eq!(candidate(&folder, 0) & !HASH_MASK, FOLDER_TAG);
        assert_ne!(candidate(&file, 0), candidate(&file, 1));
        for id in [a, candidate(&folder, 0)] {
            assert!(id != 0 && id != ROOT);
        }
        // The library folder and a folder named like the library differ.
        assert_ne!(
            candidate(&Node::folder("lib-1", ""), 0),
            candidate(&Node::folder("lib-1", "lib-1"), 0)
        );
    }

    #[test]
    fn handles_round_trip() {
        let file = Node::File("7f0c2d8e-1111-4222-8333-444455556666".into());
        let id = candidate(&file, 0);
        let handle = encode(id, &file);
        assert!(handle.len() <= MAX_HANDLE);
        assert_eq!(
            decode(&handle),
            Ok(Decoded::File(
                id,
                Some("7f0c2d8e-1111-4222-8333-444455556666".into())
            ))
        );
        assert_eq!(decode(&encode(ROOT, &Node::Root)), Ok(Decoded::Root));
        let folder = Node::folder("lib-1", "a/b");
        let fid = candidate(&folder, 0);
        assert_eq!(
            decode(&encode(fid, &folder)),
            Ok(Decoded::Folder(fid, Some("lib-1".into())))
        );
        // Garbage is a bad handle, not a panic.
        for data in [
            vec![],
            vec![2; 9],
            vec![1, 0, 0, 0, 0, 0, 0, 0, 0],
            vec![1; 65],
        ] {
            assert_eq!(decode(&data), Err(HandleError::Bad));
        }
    }

    #[test]
    fn a_long_owner_is_left_out_of_the_handle() {
        let file = Node::File("x".repeat(60));
        let id = candidate(&file, 0);
        let handle = encode(id, &file);
        assert_eq!(handle.len(), HEAD);
        // This run knows it; a new run does not.
        let ids = Ids::new();
        assert_eq!(ids.id(&file), id);
        assert_eq!(ids.resolve(decode(&handle).unwrap()), Ok(id));
        assert_eq!(
            Ids::new().resolve(decode(&handle).unwrap()),
            Err(HandleError::Stale)
        );
    }

    #[test]
    fn a_handle_is_taken_back_after_a_restart() {
        let file = Node::File("file-1".into());
        let first = Ids::new();
        let id = first.id(&file);
        let handle = encode(id, &file);
        let second = Ids::new();
        assert_eq!(second.resolve(decode(&handle).unwrap()), Ok(id));
        assert_eq!(second.get(id), Some(Found::Node(file.clone())));
        assert_eq!(second.id(&file), id);

        let folder = Node::folder("lib-1", "Show");
        let fid = first.id(&folder);
        let handle = encode(fid, &folder);
        let third = Ids::new();
        assert_eq!(third.resolve(decode(&handle).unwrap()), Ok(fid));
        assert_eq!(third.get(fid), Some(Found::Cold("lib-1".into())));
        // Listing the library finds it.
        assert_eq!(third.id(&folder), fid);
        assert_eq!(third.get(fid), Some(Found::Node(folder)));
    }

    #[test]
    fn a_collision_probes_and_a_taken_id_is_stale() {
        let ids = Ids::new();
        let a = Node::File("a".into());
        let b = Node::File("b".into());
        // Force b's first candidate onto a's.
        let taken = candidate(&b, 0);
        ids.inner.lock().unwrap().put(taken, a.clone());
        let id = ids.id(&b);
        assert_eq!(id, candidate(&b, 1));
        // A handle of b from a run where b had its first candidate is stale.
        let old = encode(taken, &b);
        assert_eq!(ids.resolve(decode(&old).unwrap()), Err(HandleError::Stale));
        // A folder of another library cannot take a cold folder's id.
        let cold = Node::folder("lib-1", "x");
        let cold_id = candidate(&cold, 0);
        let fresh = Ids::new();
        fresh
            .resolve(Decoded::Folder(cold_id, Some("lib-2".into())))
            .unwrap();
        assert_ne!(fresh.id(&cold), cold_id);
    }
}
