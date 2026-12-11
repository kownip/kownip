use super::*;
use std::path::PathBuf;
pub(super) fn fixture() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".");
    let corpus = std::env::var_os("VOD_TEST_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let local = root.join("tests/corpus/files");
            if local.is_dir() {
                return local;
            }
            let dotgit = std::fs::read_to_string(root.join(".git")).unwrap();
            PathBuf::from(dotgit.trim().strip_prefix("gitdir: ").unwrap())
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("tests/corpus/files")
        });
    std::fs::read(corpus.join("avc_aac.mp4")).unwrap()
}
pub(super) fn find_child(bytes: &[u8], parent: Option<&AtomInfo>, name: &[u8; 4]) -> AtomInfo {
    let mut atoms = Vec::new();
    if let Some(p) = parent {
        atoms = child_atoms(bytes, p).unwrap();
    } else {
        walk_atoms(bytes, 0, true, |a| {
            atoms.push(*a);
            Ok(())
        })
        .unwrap();
    }
    *atoms.iter().find(|a| a.is(name)).unwrap()
}
fn first_track_atom(bytes: &[u8], path: &[[u8; 4]]) -> AtomInfo {
    let mut atom = find_child(bytes, None, b"moov");
    atom = find_child(bytes, Some(&atom), b"trak");
    for name in path {
        atom = find_child(bytes, Some(&atom), name);
    }
    atom
}
fn dup_traks(n: usize) -> Vec<u8> {
    let data = fixture();
    let moov = find_child(&data, None, b"moov");
    let children = child_atoms(&data, &moov).unwrap();
    let first = children.iter().find(|a| a.is(b"trak")).unwrap();
    let mut payload = Vec::new();
    for a in &children {
        if !a.is(b"trak") {
            payload.extend_from_slice(a.raw(&data));
        }
    }
    for _ in 0..n {
        payload.extend_from_slice(first.raw(&data));
    }
    let mut out = data[..moov.start].to_vec();
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(b"moov");
    out.extend(payload);
    out
}
