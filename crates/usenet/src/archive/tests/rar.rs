// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/archive/tests/rar.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use crate::archive::rar::{Entry, Scanner, Step};
use crate::archive::Error;

use super::fixture;

struct Scan {
    entries: Vec<Entry>,
}

/// Drives the scanner. `whole` hands it the full volume once; otherwise it only
/// ever gets exactly the window it asked for, like a caller fetching segments.
fn scan(vol: &[u8], whole: bool) -> Result<Scan, Error> {
    let mut scanner = Scanner::new();
    let mut entries = Vec::new();
    let (mut at, mut buf) = (0, if whole { vol } else { &vol[..0] });
    let mut last = None;
    loop {
        match scanner.next(at, buf)? {
            Step::Need { offset, len } => {
                assert!(
                    !whole,
                    "whole volume given, yet scanner needs {offset}+{len}"
                );
                assert_ne!(last, Some((offset, len)), "scanner stuck at {offset}");
                last = Some((offset, len));
                let start = usize::try_from(offset).expect("fixture offsets fit usize");
                let end = (start + usize::try_from(len).expect("small len")).min(vol.len());
                at = offset;
                buf = &vol[start..end];
            }
            Step::Entry(entry) => {
                last = None;
                entries.push(entry);
            }
            Step::Key(_) => return Err(Error::WrongPassword),
            Step::End { .. } => {
                return Ok(Scan { entries });
            }
        }
    }
}

#[test]
fn encryption_is_reported() {
    // `scan` answers a key request with this error.
    for name in [
        "Rar.encrypted_filesAndHeader.rar",
        "Rar5.encrypted_filesAndHeader.rar",
    ] {
        assert_eq!(
            scan(&fixture(name), false).err(),
            Some(Error::WrongPassword),
            "{name}"
        );
    }
    for name in [
        "Rar.encrypted_filesOnly.rar",
        "Rar5.encrypted_filesOnly.rar",
    ] {
        let scan = scan(&fixture(name), false).unwrap();
        assert_eq!(scan.entries.len(), 3, "{name}");
        assert!(
            scan.entries
                .iter()
                .all(|e| e.encrypted && e.crypt.is_some()),
            "{name}"
        );
    }
}
