use std::fs::File;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use rars::{ArchiveVersion, Builder};
use sevenz_rust2::encoder_options::AesEncoderOptions;
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, Password};

use super::*;
use crate::password::Passwords;

const INDEX: &[u8] = include_bytes!("../../../par2/tests/fixtures/set.par2");
const VOLUME: &[u8] = include_bytes!("../../../par2/tests/fixtures/set.vol0+3.par2");

fn mkv(len: usize) -> Vec<u8> {
    let mut data: Vec<u8> = (0..len).map(|i| (i / 7 % 251) as u8).collect();
    data[..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
    data
}

fn limits() -> Limits {
    Limits {
        threads: 2,
        reserve: 0,
        ..Limits::new(|_| Some(1 << 40))
    }
}

fn posted(dir: &Path, files: &[(&str, &[u8])]) -> Vec<Posted> {
    files
        .iter()
        .enumerate()
        .map(|(i, (name, data))| {
            let path = dir.join(format!("raw-{i}"));
            std::fs::write(&path, data).unwrap();
            Posted {
                path,
                subject: (*name).to_owned(),
                yenc: None,
                par2: None,
                holes: Vec::new(),
            }
        })
        .collect()
}

fn password(text: &str) -> Passwords {
    let mut passwords = Passwords::default();
    passwords.push(text);
    passwords
}

/// Unpacks `files`, stages what came out and reads it back, by path.
fn run(
    files: &[(&str, &[u8])],
    passwords: &Passwords,
    limits: &Limits,
) -> Result<Vec<(String, Vec<u8>)>, UnpackError> {
    let dir = tempfile::tempdir().unwrap();
    let posted = posted(dir.path(), files);
    let (out, ready) = (dir.path().join("out"), dir.path().join("ready"));
    let ctl = Control::default();
    let result = unpack(&posted, &out, "Release", passwords, limits, &ctl);
    // Whatever the post says, only these names appear, and nothing beside the folder.
    for entry in std::fs::read_dir(&out).unwrap() {
        let entry = entry.unwrap();
        assert!(entry.file_type().unwrap().is_file());
        entry
            .file_name()
            .to_str()
            .unwrap()
            .parse::<usize>()
            .unwrap();
    }
    let unpacked = result?;
    unpacked.stage(&ready).unwrap();
    let mut found = Vec::new();
    let mut folders = vec![ready.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let name = path.strip_prefix(&ready).unwrap();
                let name = name.to_str().unwrap().replace('\\', "/");
                found.push((name, std::fs::read(&path).unwrap()));
            }
        }
    }
    found.sort();
    assert_eq!(
        unpacked.bytes(),
        found.iter().map(|(_, data)| data.len() as u64).sum::<u64>()
    );
    Ok(found)
}

fn fault(result: Result<Vec<(String, Vec<u8>)>, UnpackError>) -> Fault {
    result.unwrap_err().fault
}

fn rar(version: ArchiveVersion, members: &[(&str, &[u8])]) -> Builder {
    let mut builder = Builder::new(version).compression_level(Some(3));
    for (name, data) in members {
        builder
            .add_bytes(name.as_bytes().to_vec(), data.to_vec(), None, None)
            .unwrap();
    }
    builder
}

fn sevenzip(members: Vec<(ArchiveEntry, &[u8])>, password: Option<&str>) -> Vec<u8> {
    let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let mut methods = vec![EncoderConfiguration::new(EncoderMethod::LZMA2)];
    if let Some(password) = password {
        methods.insert(0, AesEncoderOptions::new(Password::new(password)).into());
    }
    writer.set_content_methods(methods);
    for (entry, data) in members {
        writer.push_archive_entry(entry, Some(data)).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn member(name: &str) -> ArchiveEntry {
    ArchiveEntry::new_file(name)
}

#[test]
fn compressed_archives_unpack_byte_exact() {
    let movie = mkv(200_000);
    let archives = [
        (
            "Movie.rar",
            rar(ArchiveVersion::Rar50, &[("Dir/Movie.mkv", &movie)]),
        ),
        (
            "Movie.rar",
            rar(ArchiveVersion::Rar29, &[("Dir\\Movie.mkv", &movie)]),
        ),
    ];
    for (name, builder) in archives {
        let bytes = builder.to_bytes().unwrap();
        assert!(bytes.len() < movie.len() / 2, "it is compressed");
        let found = run(&[(name, &bytes)], &Passwords::default(), &limits()).unwrap();
        assert_eq!(found, [("Dir/Movie.mkv".to_owned(), movie.clone())]);
    }
    let bytes = sevenzip(vec![(member("Dir/Movie.mkv"), &movie)], None);
    let (a, b) = bytes.split_at(bytes.len() / 2);
    for files in [
        vec![("Movie.7z", bytes.as_slice())],
        vec![("Movie.7z.002", b), ("Movie.7z.001", a)],
    ] {
        let found = run(&files, &Passwords::default(), &limits()).unwrap();
        assert_eq!(found, [("Dir/Movie.mkv".to_owned(), movie.clone())]);
    }
}

#[test]
fn volumes_made_by_winrar_unpack_in_any_order_and_not_when_one_is_missing() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/archive/testdata");
    let part = |n| {
        let path = folder.join(format!("Rar4.multi.part0{n}.rar"));
        std::fs::read(path).unwrap()
    };
    let movie = mkv(1000);
    // Names that say nothing: the order is in the headers.
    let mut files: Vec<(String, Vec<u8>)> = [3, 1, 7, 2, 6, 5, 4]
        .map(|n| (format!("{n}x"), part(n)))
        .to_vec();
    files.push(("Movie.mkv".into(), movie));
    let unpack = |files: &[(String, Vec<u8>)]| {
        let files: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(name, data)| (name.as_str(), data.as_slice()))
            .collect();
        run(&files, &Passwords::default(), &limits())
    };
    let found = unpack(&files).unwrap();
    let sizes: Vec<(&str, usize)> = found
        .iter()
        .map(|(name, data)| (name.as_str(), data.len()))
        .collect();
    let expected = [
        ("Movie.mkv", 1000),
        ("jpg/test.jpg", 40_372),
        ("тест.txt", 15_498),
    ];
    assert_eq!(sizes, expected);
    assert!(found[1].1.starts_with(&[0xff, 0xd8, 0xff]));
    for gone in [0, 2] {
        let mut fewer = files.clone();
        fewer.remove(gone);
        assert_eq!(fault(unpack(&fewer)), Fault::Damaged);
    }
}

#[test]
fn passwords_open_compressed_archives_and_a_wrong_or_missing_one_does_not() {
    let movie = mkv(60_000);
    let locked = |version, headers| {
        rar(version, &[("Movie.mkv", &movie)])
            .password(Some(b"secret".to_vec()))
            .header_encryption(headers)
            .to_bytes()
            .unwrap()
    };
    for (name, bytes) in [
        ("Movie.rar", locked(ArchiveVersion::Rar50, false)),
        ("Movie.rar", locked(ArchiveVersion::Rar50, true)),
        ("Movie.rar", locked(ArchiveVersion::Rar29, false)),
        (
            "Movie.7z",
            sevenzip(vec![(member("Movie.mkv"), &movie)], Some("secret")),
        ),
    ] {
        let files = [(name, bytes.as_slice())];
        let both = password("mistaken").and(&password("secret"));
        let found = run(&files, &both, &limits()).unwrap();
        assert_eq!(found, [("Movie.mkv".to_owned(), movie.clone())]);
        let error = run(&files, &Passwords::default(), &limits()).unwrap_err();
        assert_eq!(error.fault, Fault::Password, "{error}");
        let error = run(&files, &password("mistaken"), &limits()).unwrap_err();
        assert!(matches!(error.fault, Fault::Password | Fault::Damaged));
        assert!(!error.to_string().contains("mistaken"));
    }
}

#[test]
fn nested_archives_unpack_and_samples_and_programs_stay_out() {
    let (movie, sample) = (mkv(90_000), mkv(5_000));
    let inner = rar(
        ArchiveVersion::Rar50,
        &[("9f8e7d6c5b4a39281706f5e4d3c2b1a0.mkv", &movie)],
    )
    .to_bytes()
    .unwrap();
    let outer = sevenzip(
        vec![
            (member("Sub/inner.rar"), &inner),
            (member("sample/sample.mkv"), &sample),
            (member("run.exe"), b"MZ"),
            (member("Movie.srt"), b"1"),
        ],
        None,
    );
    let found = run(
        &[("Movie.7z", &outer), ("Movie.nfo", b"hello")],
        &Passwords::default(),
        &limits(),
    )
    .unwrap();
    // The obfuscated video is called after the release.
    assert_eq!(
        found,
        [
            ("Movie.srt".to_owned(), b"1".to_vec()),
            ("Sub/Release.mkv".to_owned(), movie),
        ]
    );
}

#[test]
fn names_and_links_of_an_archive_never_leave_the_folder() {
    let movie = mkv(10_000);
    let mut link = member("link");
    link.has_windows_attributes = true;
    link.windows_attributes = 0o120_777 << 16 | 0x8000;
    let bytes = sevenzip(
        vec![
            (member("../../../Evil.Movie.One.mkv"), &movie),
            (member("/etc/Movie.mkv"), &movie),
            (member("C:\\Windows\\Win.Movie.Two.mkv"), &movie),
            (link, b"/etc/passwd"),
        ],
        None,
    );
    let found = run(&[("a.7z", &bytes)], &Passwords::default(), &limits()).unwrap();
    let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "C_/Windows/Win.Movie.Two.mkv",
            "Evil.Movie.One.mkv",
            "etc/Movie.mkv"
        ]
    );

    let mut builder = rar(ArchiveVersion::Rar50, &[("Movie.mkv", &movie)]);
    builder
        .add_unix_symlink(
            b"Movie.srt".to_vec(),
            b"/etc/passwd".to_vec(),
            false,
            None,
            None,
        )
        .unwrap();
    let bytes = builder.to_bytes().unwrap();
    let found = run(&[("a.rar", &bytes)], &Passwords::default(), &limits()).unwrap();
    assert_eq!(found, [("Movie.mkv".to_owned(), movie)]);
}

#[test]
fn an_archive_over_a_limit_or_the_free_space_is_refused_before_it_is_written() {
    let movie = mkv(400_000);
    let seven = sevenzip(vec![(member("Movie.mkv"), &movie)], None);
    let five = rar(ArchiveVersion::Rar50, &[("Movie.mkv", &movie)]);
    let five = five.to_bytes().unwrap();
    for (name, bytes) in [("a.7z", &seven), ("a.rar", &five)] {
        let files = [(name, bytes.as_slice())];
        let refused = |limits| fault(run(&files, &Passwords::default(), &limits));
        let bomb = Limits {
            ratio: 0,
            bytes: 399_999,
            ..limits()
        };
        assert_eq!(refused(bomb), Fault::Unusable);
        assert_eq!(
            refused(Limits {
                files: 0,
                ..limits()
            }),
            Fault::Unusable
        );
        let full = Limits {
            free: |_| Some(399_999),
            ..limits()
        };
        assert_eq!(refused(full), Fault::Disk);
        let whole = Limits {
            ratio: 0,
            bytes: 400_000,
            files: 1,
            free: |_| Some(400_000),
            ..limits()
        };
        assert!(run(&files, &Passwords::default(), &whole).is_ok());
    }
}

#[test]
fn damaged_archives_and_files_are_told_apart_from_unusable_ones() {
    let movie = mkv(50_000);
    let none = Passwords::default();
    let whole = rar(ArchiveVersion::Rar50, &[("Movie.mkv", &movie)]);
    for mut bytes in [
        whole.to_bytes().unwrap(),
        sevenzip(vec![(member("Movie.mkv"), &movie)], None),
    ] {
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xff;
        let name = if bytes.starts_with(b"Rar") {
            "a.rar"
        } else {
            "a.7z"
        };
        let result = run(&[(name, &bytes)], &none, &limits());
        assert_eq!(fault(result), Fault::Damaged);
    }
    let result = run(&[("Movie.mkv", b"not a movie")], &none, &limits());
    assert_eq!(fault(result), Fault::Unusable);
    let result = run(&[("Movie.txt", b"text")], &none, &limits());
    assert_eq!(fault(result), Fault::Unusable);
    let result = run(&[("other.nzb", b"<nzb/>")], &none, &limits());
    assert_eq!(fault(result), Fault::Unusable);
}

#[test]
fn a_cancel_stops_an_unpack_and_a_second_stage_starts_clean() {
    let dir = tempfile::tempdir().unwrap();
    let movie = mkv(50_000);
    let bytes = sevenzip(vec![(member("Movie.mkv"), &movie)], None);
    let posted = posted(dir.path(), &[("a.7z", &bytes)]);
    let ctl = Control::default();
    ctl.cancel();
    let out = dir.path().join("out");
    let none = Passwords::default();
    let error = unpack(&posted, &out, "R", &none, &limits(), &ctl).unwrap_err();
    assert_eq!(error.fault, Fault::Cancelled);

    // A stage that stopped half way leaves only its own folder, which the next one drops.
    let ready = dir.path().join("ready");
    std::fs::create_dir_all(ready.with_extension("part")).unwrap();
    std::fs::write(ready.with_extension("part").join("torn.mkv"), b"torn").unwrap();
    std::fs::remove_dir_all(&out).unwrap();
    let ctl = Control::default();
    let unpacked = unpack(&posted, &out, "R", &none, &limits(), &ctl).unwrap();
    unpacked.stage(&ready).unwrap();
    assert!(!ready.with_extension("part").exists());
    let names: Vec<_> = std::fs::read_dir(&ready)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["Movie.mkv"]);
}

/// The files of the PAR2 fixture: `a.bin` and `b.bin`.
fn content(length: u64) -> Vec<u8> {
    (0..length)
        .map(|i| ((i * 31 + i / 251) % 256).to_le_bytes()[0])
        .collect()
}

fn par2(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn missing_articles_and_files_are_repaired_whatever_they_are_called() {
    let dir = tempfile::tempdir().unwrap();
    let ctl = Control::default();
    let mut a = content(100_000);
    // Its start is missing, so only a later slice tells which file it is.
    a[..4000].fill(0);
    let mut files = posted(dir.path(), &[("obfuscated1", &a), ("obfuscated2", b"")]);
    files[0].holes.push(0..4000);
    files[1].holes = vec![Posted::LOST];

    let mut repair = Repair::default();
    assert_eq!(repair.sets(), 0);
    repair.add(&par2(dir.path(), "i", INDEX), &ctl).unwrap();
    assert_eq!(repair.sets(), 1);
    repair
        .check(&mut files, dir.path(), &limits(), &ctl)
        .unwrap();
    assert_eq!(files.len(), 2, "the lost file is the one to rebuild");
    assert_eq!(repair.short_of(), Some(3));
    repair.add(&par2(dir.path(), "v", VOLUME), &ctl).unwrap();
    assert_eq!(repair.short_of(), Some(0));
    repair.run(&mut files, &limits(), &ctl).unwrap();
    for (file, length) in files.iter().zip([100_000, 8192]) {
        assert!(file.holes.is_empty());
        assert_eq!(std::fs::read(&file.path).unwrap(), content(length));
    }
    assert_eq!(files[0].name(), "a.bin");
    assert_eq!(files[1].name(), "b.bin");
}

#[test]
fn damage_beyond_the_recovery_data_fails_only_for_a_needed_file() {
    let dir = tempfile::tempdir().unwrap();
    let ctl = Control::default();
    let mut a = content(100_000);
    a[..5 * 4096].fill(0);
    let mut repair = Repair::default();
    for (name, bytes) in [("i", INDEX), ("v", VOLUME)] {
        repair.add(&par2(dir.path(), name, bytes), &ctl).unwrap();
    }
    let mut files = posted(dir.path(), &[("a", &a), ("b", &content(8192))]);
    // No article said so: the checksums do.
    repair
        .check(&mut files, dir.path(), &limits(), &ctl)
        .unwrap();
    assert_eq!(files[0].holes.len(), 5);
    assert_eq!(repair.short_of(), Some(2));
    // `a.bin` is nothing the library takes.
    repair.run(&mut files, &limits(), &ctl).unwrap();
    assert!(!files[0].holes.is_empty() && files[1].holes.is_empty());

    repair
        .check(&mut files, dir.path(), &limits(), &ctl)
        .unwrap();
    files[0].subject = "Movie.mkv".into();
    let error = repair.run(&mut files, &limits(), &ctl).unwrap_err();
    assert_eq!(error.fault, Fault::Damaged);
    assert!(error.reason.contains("5 PAR2 blocks needed, 3 available"));
    let out = dir.path().join("out");
    let none = Passwords::default();
    let error = unpack(&files, &out, "R", &none, &limits(), &ctl).unwrap_err();
    assert_eq!(error.fault, Fault::Damaged);
    assert!(File::open(out).is_ok());
}

/// A PAR2 set of files that are `lengths` long, with slices of `slice` bytes: one slice
/// each, whose checksum is nothing's.
fn claims(slice: u64, lengths: &[u64]) -> Vec<u8> {
    use md5::{Digest as _, Md5};
    let ids: Vec<[u8; 16]> = (1..).map(|n| [n; 16]).take(lengths.len()).collect();
    let mut main = slice.to_le_bytes().to_vec();
    main.extend_from_slice(&u32::try_from(ids.len()).unwrap().to_le_bytes());
    main.extend(ids.iter().flatten());
    let set: [u8; 16] = Md5::digest(&main).into();
    let packet = |kind: &[u8; 16], body: &[u8]| {
        let tail = [&set[..], kind, body].concat();
        let length = 32 + tail.len() as u64;
        [
            &b"PAR2\0PKT"[..],
            &length.to_le_bytes(),
            &Md5::digest(&tail),
            &tail,
        ]
        .concat()
    };
    let mut out = packet(b"PAR 2.0\0Main\0\0\0\0", &main);
    for (id, length) in ids.iter().zip(lengths) {
        let file = [&id[..], &[7; 32], &length.to_le_bytes(), b"Movie.mkv\0\0\0"].concat();
        out.extend(packet(b"PAR 2.0\0FileDesc", &file));
        out.extend(packet(
            b"PAR 2.0\0IFSC\0\0\0\0",
            &[&id[..], &[9; 20]].concat(),
        ));
    }
    out
}

#[test]
fn a_par2_set_cannot_make_files_far_larger_than_its_post() {
    const TIB: u64 = 1 << 40;
    let small = Limits {
        free: |_| Some(1 << 30),
        ..limits()
    };
    for (slice, lengths, limits, expected) in [
        (TIB, &[TIB][..], limits(), Fault::Unusable),
        // Each is within the limits, all of them are not.
        (4 << 20, &[4 << 20; 200], limits(), Fault::Unusable),
        (1 << 29, &[1 << 29, 1 << 29, 1 << 29], small, Fault::Disk),
        // Together more than a `u64` holds.
        (1 << 63, &[1 << 63, 1 << 63], limits(), Fault::Unusable),
    ] {
        let limits = Limits {
            bytes: if expected == Fault::Disk {
                TIB
            } else {
                64 << 20
            },
            ..limits
        };
        let dir = tempfile::tempdir().unwrap();
        let ctl = Control::default();
        let mut repair = Repair::default();
        let set = par2(dir.path(), "i", &claims(slice, lengths));
        repair.add(&set, &ctl).unwrap();
        assert_eq!(repair.sets(), 1);
        let mut files = posted(dir.path(), &[("a", b"small")]);
        let refused = repair.check(&mut files, dir.path(), &limits, &ctl);
        assert_eq!(refused.unwrap_err().fault, expected);
        let made = std::fs::read_dir(dir.path()).unwrap();
        for entry in made {
            assert!(entry.unwrap().metadata().unwrap().len() < 64 << 10);
        }
    }
}

/// Nothing is kept for each slice a huge file could have: the set has only a few.
#[test]
fn a_file_far_longer_than_those_of_the_set_is_compared_at_little_cost() {
    let dir = tempfile::tempdir().unwrap();
    let ctl = Control::default();
    let mut files = posted(dir.path(), &[("a", b"")]);
    File::options()
        .write(true)
        .open(&files[0].path)
        .unwrap()
        .set_len(1 << 42)
        .unwrap();
    files[0].holes.push(0..4096);
    let mut repair = Repair::default();
    repair.add(&par2(dir.path(), "i", INDEX), &ctl).unwrap();
    repair.name(&mut files, &ctl).unwrap();
    assert_eq!(files[0].par2, None);
}
