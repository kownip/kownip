use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};

use moss_par2::disk::{damage, rebuild, slice_checksum, DiskError, Effort, Volumes};
use moss_par2::{Error, RepairSet};

const INDEX: &[u8] = include_bytes!("fixtures/set.par2");
const VOLUME: &[u8] = include_bytes!("fixtures/set.vol0+3.par2");
static GO: AtomicBool = AtomicBool::new(false);
/// So little memory that a slice takes many stripes.
const SMALL: Effort = Effort {
    threads: 3,
    memory: 1,
};

fn content(length: u64) -> Vec<u8> {
    (0..length)
        .map(|i| ((i * 31 + i / 251) % 256).to_le_bytes()[0])
        .collect()
}

fn volumes(dir: &Path, parts: &[&[u8]]) -> Volumes {
    let mut volumes = Volumes::default();
    for (i, part) in parts.iter().enumerate() {
        let path = dir.join(format!("{i}.par2"));
        std::fs::write(&path, part).unwrap();
        volumes.add(&path, &GO).unwrap();
    }
    volumes
}

/// The files of `set`, whole, in `dir`.
fn sources(dir: &Path, set: &RepairSet<'_>) -> Vec<PathBuf> {
    set.sources()
        .iter()
        .enumerate()
        .map(|(i, source)| {
            let path = dir.join(format!("{i}.bin"));
            std::fs::write(&path, content(source.file.length)).unwrap();
            path
        })
        .collect()
}

fn open(paths: &[PathBuf]) -> Vec<File> {
    let open = |p| OpenOptions::new().read(true).write(true).open(p).unwrap();
    paths.iter().map(open).collect()
}

fn optional(paths: &[PathBuf]) -> Vec<Option<File>> {
    open(paths).into_iter().map(Some).collect()
}

/// Puts zeros over slice `index`.
fn damage_slice(set: &RepairSet<'_>, paths: &[PathBuf], index: usize) {
    let (source, range) = set.source(index).unwrap();
    let mut bytes = std::fs::read(&paths[source]).unwrap();
    bytes[usize::try_from(range.start).unwrap()..usize::try_from(range.end).unwrap()].fill(0);
    std::fs::write(&paths[source], bytes).unwrap();
}

#[test]
fn damaged_slices_are_found_and_rebuilt_byte_exact() {
    let dir = tempfile::tempdir().unwrap();
    let volumes = volumes(dir.path(), &[INDEX, VOLUME]);
    let sets = volumes.sets();
    let [set] = sets.as_slice() else {
        panic!("one set, not {}", sets.len())
    };
    assert_eq!(volumes.recovery(set), 3);
    let paths = sources(dir.path(), set);
    let count = AtomicU64::new(0);
    assert_eq!(damage(set, &optional(&paths), 4, &GO, &count).unwrap(), []);

    // The last slice of each file is short.
    let last = set.inputs().unwrap().len() - 1;
    let missing = [0, set.sources()[0].slices.end - 1, last];
    for index in missing {
        damage_slice(set, &paths, index);
    }
    assert_eq!(
        damage(set, &optional(&paths), 4, &GO, &count).unwrap(),
        missing
    );
    let first = File::open(&paths[0]).unwrap();
    let found = |position| slice_checksum(&first, set.slice_size() as u64, position, &GO).unwrap();
    let expected = &set.sources()[0].file.slices;
    assert_ne!(found(0), expected[0]);
    assert_eq!(found(1), expected[1]);

    let progress = AtomicU64::new(0);
    rebuild(
        &volumes,
        set,
        &open(&paths),
        &missing,
        SMALL,
        &GO,
        &progress,
    )
    .unwrap();
    assert_eq!(progress.into_inner(), last as u64 + 1);
    for (path, source) in paths.iter().zip(set.sources()) {
        assert_eq!(std::fs::read(path).unwrap(), content(source.file.length));
    }
}

#[test]
fn a_whole_missing_file_is_rebuilt() {
    let (index, volume): (&[u8], &[u8]) = (
        include_bytes!("fixtures/odd.par2"),
        include_bytes!("fixtures/odd.vol5+3.par2"),
    );
    let dir = tempfile::tempdir().unwrap();
    let volumes = volumes(dir.path(), &[volume, index]);
    let sets = volumes.sets();
    let set = &sets[0];
    let paths = sources(dir.path(), set);
    let gone = set
        .sources()
        .iter()
        .position(|s| s.file.length == 257)
        .unwrap();
    std::fs::remove_file(&paths[gone]).unwrap();
    let there: Vec<_> = paths.iter().map(|path| File::open(path).ok()).collect();
    let lost = damage(set, &there, 2, &GO, &AtomicU64::new(0)).unwrap();
    assert_eq!(lost, set.sources()[gone].slices.clone().collect::<Vec<_>>());
    File::create_new(&paths[gone])
        .unwrap()
        .set_len(257)
        .unwrap();
    let files = open(&paths);
    rebuild(&volumes, set, &files, &lost, SMALL, &GO, &AtomicU64::new(0)).unwrap();
    assert_eq!(std::fs::read(&paths[gone]).unwrap(), content(257));
}

#[test]
fn damaged_recovery_packets_are_not_counted_and_a_cancel_stops() {
    let dir = tempfile::tempdir().unwrap();
    let mut torn = VOLUME.to_vec();
    let at = torn
        .windows(16)
        .position(|w| w == b"PAR 2.0\0RecvSlic")
        .unwrap();
    torn[at + 100] ^= 1;
    let volumes = volumes(dir.path(), &[&torn, &INDEX[..INDEX.len() - 9], INDEX]);
    let sets = volumes.sets();
    let set = &sets[0];
    assert_eq!(volumes.recovery(set), 2);
    let paths = sources(dir.path(), set);
    for missing in [0, 1, 2] {
        damage_slice(set, &paths, missing);
    }
    let files = open(&paths);
    let run = |cancelled, missing: &[usize]| {
        let progress = AtomicU64::new(0);
        let cancelled = AtomicBool::new(cancelled);
        rebuild(&volumes, set, &files, missing, SMALL, &cancelled, &progress)
    };
    assert!(matches!(
        run(false, &[0, 1, 2]),
        Err(DiskError::Par2(Error::InsufficientRecovery))
    ));
    assert!(matches!(
        run(true, &[0, 1]),
        Err(DiskError::Par2(Error::Cancelled))
    ));
    // Slice 2 is damaged too, so what is rebuilt without saying so is refused.
    assert!(matches!(
        run(false, &[0, 1]),
        Err(DiskError::Par2(Error::Slice { .. }))
    ));
}

/// Also a check on time: it is slow when each false packet costs a read of a whole buffer.
#[test]
fn a_set_behind_a_great_many_false_packets_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let mut file = b"PAR2\0PKT".repeat(1 << 18);
    // Across the end of a read, too.
    file.extend_from_slice(b"PAR2");
    file.extend_from_slice(INDEX);
    let volumes = volumes(dir.path(), &[&file]);
    assert_eq!(volumes.sets().len(), 1);
}
