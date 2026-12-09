use super::*;
use crate::media;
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
// TestFrameSizeLimit from internal/mp4/limits_test.go.
#[test]
fn frame_size_limit() {
    for (size, ok) in [
        (media::MAX_FRAME_SIZE + 1, false),
        (media::MAX_FRAME_SIZE, true),
    ] {
        let mut data = fixture();
        let stsz = first_track_atom(&data, &[*b"mdia", *b"minf", *b"stbl", *b"stsz"]);
        let s = stsz.start + stsz.hdr_size;
        assert_eq!(be32(&data[s + 4..]), 0);
        data[s + 12..s + 16].copy_from_slice(&size.to_be_bytes());
        match parse_file(&data, ParseOptions::default()) {
            Ok(_) => assert!(ok),
            Err(e) => {
                assert!(!ok);
                assert!(e.is(&ERR_BAD_DATA));
            }
        }
    }
}
// TestDurationLimit from internal/mp4/limits_test.go.
#[test]
fn duration_limit() {
    for wide in [false, true] {
        for (over, ok) in [(false, true), (true, false)] {
            let mut p = vec![0; if wide { 36 } else { 24 }];
            let duration = media::MAX_DURATION_SEC as u64 * 1000 + u64::from(over);
            if wide {
                p[0] = 1;
                p[20..24].copy_from_slice(&1000u32.to_be_bytes());
                p[24..32].copy_from_slice(&duration.to_be_bytes());
            } else {
                p[12..16].copy_from_slice(&1000u32.to_be_bytes());
                p[16..20].copy_from_slice(&(duration as u32).to_be_bytes());
            }
            let mut bytes = ((p.len() + 8) as u32).to_be_bytes().to_vec();
            bytes.extend_from_slice(b"mdhd");
            bytes.extend(p);
            let mut a = AtomInfo::default();
            walk_atoms(&bytes, 0, true, |v| {
                a = *v;
                Ok(())
            })
            .unwrap();
            match super::tracks::parse_mdhd(&mut super::tracks::MetaParse::default(), &bytes, &a) {
                Ok(()) => assert!(ok),
                Err(e) => {
                    assert!(!ok);
                    assert!(e.is(&ERR_BAD_DATA));
                }
            }
        }
    }
    for (over, ok) in [(true, false), (false, true)] {
        let mut data = fixture();
        let mdhd = first_track_atom(&data, &[*b"mdia", *b"mdhd"]);
        let s = mdhd.start + mdhd.hdr_size;
        let duration = media::MAX_DURATION_SEC as u64 * 1000 + u64::from(over);
        if data[s] == 1 {
            data[s + 20..s + 24].copy_from_slice(&1000u32.to_be_bytes());
            data[s + 24..s + 32].copy_from_slice(&duration.to_be_bytes());
        } else {
            data[s + 12..s + 16].copy_from_slice(&1000u32.to_be_bytes());
            data[s + 16..s + 20].copy_from_slice(&(duration as u32).to_be_bytes());
        }
        match parse_file(&data, ParseOptions::default()) {
            Ok(_) => assert!(ok),
            Err(e) => {
                assert!(!ok);
                assert!(e.is(&ERR_BAD_DATA));
            }
        }
    }
}
// TestFrameCountLimit and TestFramesSizeLimit from internal/mp4/limits_test.go.
#[test]
fn frame_count_limit() {
    let data = fixture();
    assert!(parse_file(
        &data,
        ParseOptions {
            max_frame_count: 64,
            ..Default::default()
        }
    )
    .unwrap_err()
    .is(&ERR_BAD_DATA));
    let tracks = parse_file(&data, ParseOptions::default()).unwrap();
    // The limit is for the tracks together.
    let total: u32 = tracks.tracks.iter().map(|t| t.frame_count).sum();
    assert!(tracks.tracks.iter().all(|t| t.frame_count < total - 1));
    for (max_frame_count, ok) in [(total, true), (total - 1, false)] {
        let opts = ParseOptions {
            max_frame_count,
            ..Default::default()
        };
        assert_eq!(parse_file(&data, opts).is_ok(), ok, "{max_frame_count}");
    }
}
#[test]
fn default_frame_count_limit() {
    let tracks = parse_file(&fixture(), ParseOptions::default()).unwrap();
    let others: u32 = tracks.tracks[1..].iter().map(|t| t.frame_count).sum();
    let limit = media::max_frame_count(fixture().len() as u64) - others;
    for (count, ok) in [(limit, true), (limit + 1, false)] {
        let mut data = fixture();
        let stbl = [*b"mdia", *b"minf", *b"stbl"];
        let mut put = |name: &[u8; 4], offset: usize, values: &[u32]| {
            let a = first_track_atom(&data, &[stbl[0], stbl[1], stbl[2], *name]);
            let start = a.start + a.hdr_size + offset;
            for (i, v) in values.iter().enumerate() {
                data[start + 4 * i..start + 4 * i + 4].copy_from_slice(&v.to_be_bytes());
            }
        };
        put(b"stts", 4, &[1, count, 512]);
        put(b"stsz", 4, &[1, count]);
        put(b"stsc", 4, &[1, 1, count, 1]);
        match parse_file(&data, ParseOptions::default()) {
            Ok(tracks) => {
                assert!(ok, "{count} frames");
                assert_eq!(tracks.tracks[0].frame_count, count);
            }
            Err(e) => {
                assert!(!ok, "{count} frames: {e}");
                assert!(e.is(&ERR_BAD_DATA));
                assert!(e.to_string().contains("max frame count"), "{e}");
            }
        }
    }
}
#[test]
fn frames_size_limit() {
    let data = fixture();
    assert!(parse_file(
        &data,
        ParseOptions {
            max_frames_size: 1024,
            ..Default::default()
        }
    )
    .unwrap_err()
    .is(&ERR_BAD_DATA));
    assert!(parse_file(&data, ParseOptions::default()).is_ok());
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
// TestTrackCountLimit from internal/mp4/limits_test.go.
#[test]
fn track_count_limit() {
    for n in [64, 65] {
        assert!(
            parse_file(&dup_traks(n), ParseOptions::default()).is_ok(),
            "{n} tracks"
        );
    }
    assert!(parse_file(&dup_traks(66), ParseOptions::default())
        .unwrap_err()
        .is(&ERR_BAD_REQUEST));
    assert!(!media::track_count_exceeded(64));
    assert!(media::track_count_exceeded(65));
}
