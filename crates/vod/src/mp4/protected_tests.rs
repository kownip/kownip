//! Copy-protected (encrypted) input is refused, whatever boxes describe it.
use super::limits_tests::{find_child, fixture};
use super::*;
use crate::media;

fn bx(name: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut b = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    b.extend(name);
    b.extend(payload);
    b
}

/// `bytes` with `edit` applied to the payload of the box at `path`; every box
/// around it gets its new size. `track` picks the trak (0 video, 1 audio).
fn edit_box(
    bytes: &[u8],
    track: usize,
    path: &[&[u8; 4]],
    edit: &dyn Fn(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let Some((name, rest)) = path.split_first() else {
        return edit(bytes);
    };
    let mut atoms = Vec::new();
    walk_atoms(bytes, 0, true, |a| {
        atoms.push(*a);
        Ok(())
    })
    .unwrap();
    let nth = if *name == b"trak" { track } else { 0 };
    let target = *atoms.iter().filter(|a| a.is(name)).nth(nth).unwrap();
    let mut out = bytes[..target.start].to_vec();
    out.extend(bx(
        name,
        &edit_box(target.payload(bytes), track, rest, edit),
    ));
    out.extend(&bytes[target.start + target.raw(bytes).len()..]);
    out
}

const STBL: [&[u8; 4]; 5] = [b"moov", b"trak", b"mdia", b"minf", b"stbl"];

fn edit_stbl(data: &[u8], track: usize, edit: &dyn Fn(&[u8]) -> Vec<u8>) -> Vec<u8> {
    edit_box(data, track, &STBL, edit)
}

/// The track's one sample entry, rewritten as a protected one: the new type and
/// a `sinf` with the original format and the scheme.
fn protect_entry(entry: &[u8], name: &[u8; 4], scheme: &[u8; 4]) -> Vec<u8> {
    let mut schm = vec![0; 4];
    schm.extend(scheme);
    schm.extend([0, 1, 0, 0]);
    let mut sinf = bx(b"frma", &entry[4..8]);
    sinf.extend(bx(b"schm", &schm));
    let mut payload = entry[8..].to_vec();
    payload.extend(bx(b"sinf", &sinf));
    bx(name, &payload)
}

/// The `stsd` payload with `entries` as its sample entries.
fn stsd_payload(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut p = vec![0; 4];
    p.extend((entries.len() as u32).to_be_bytes());
    p.extend(entries.concat());
    p
}

fn edit_entries(data: &[u8], track: usize, edit: &dyn Fn(&[u8]) -> Vec<Vec<u8>>) -> Vec<u8> {
    let mut path = STBL.to_vec();
    path.push(b"stsd");
    edit_box(data, track, &path, &|stsd| stsd_payload(&edit(&stsd[8..])))
}

fn refused(data: &[u8]) -> bool {
    match parse_file(data, ParseOptions::default()) {
        Ok(_) => false,
        Err(e) => {
            assert!(e.is(&media::ERR_PROTECTED), "{e}");
            true
        }
    }
}

#[test]
fn protected_sample_entries_refuse_the_file() {
    let data = fixture();
    assert!(
        find_child(&data, None, b"moov").start > find_child(&data, None, b"mdat").start,
        "the edits grow moov, so it must follow mdat"
    );
    for (track, name, scheme) in [
        (0, b"encv", b"cenc"),
        (1, b"enca", b"cenc"),
        (1, b"enca", b"cbcs"),
        (0, b"drmi", b"itun"),
        (1, b"drms", b"itun"),
    ] {
        let file = edit_entries(&data, track, &|e| vec![protect_entry(e, name, scheme)]);
        assert!(refused(&file), "{}", String::from_utf8_lossy(name));
    }
}

#[test]
fn encv_with_senc_refuses_the_file() {
    let file = edit_entries(&fixture(), 0, &|e| vec![protect_entry(e, b"encv", b"cenc")]);
    let file = edit_stbl(&file, 0, &|stbl| {
        let mut out = stbl.to_vec();
        out.extend(bx(b"senc", &[0; 8]));
        out
    });
    assert!(refused(&file));
}

#[test]
fn saiz_or_senc_alone_refuses_the_file() {
    for name in [b"saiz", b"senc"] {
        let file = edit_stbl(&fixture(), 1, &|stbl| {
            let mut out = stbl.to_vec();
            out.extend(bx(name, &[0; 9]));
            out
        });
        assert!(refused(&file), "{}", String::from_utf8_lossy(name));
    }
}

#[test]
fn one_protected_entry_of_two_refuses_the_file() {
    let protect = |e: &[u8]| protect_entry(e, b"encv", b"cenc");
    let first = edit_entries(&fixture(), 0, &|e| vec![protect(e), e.to_vec()]);
    assert!(refused(&first), "protected entry first");
    let last = edit_entries(&fixture(), 0, &|e| vec![e.to_vec(), protect(e)]);
    assert!(refused(&last), "protected entry last");
    let clear = edit_entries(&fixture(), 0, &|e| vec![e.to_vec(), e.to_vec()]);
    assert!(!refused(&clear), "two clear entries still play");
}
