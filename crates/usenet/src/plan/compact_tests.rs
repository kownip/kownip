use std::sync::Arc;

use super::{CompactError, Source};
use crate::archive::crypt::{Crypt, Key};
use crate::archive::{Member, Part};
use crate::layout::{Layout, Segment};

fn segment(id: &str, size: u64) -> Segment {
    Segment {
        message_id: id.to_string(),
        size,
        begin: None,
        alternates: Vec::new(),
    }
}

fn plain(segments: Vec<Segment>) -> Source {
    Source::Plain {
        layout: Arc::new(Layout::new(segments).unwrap()),
    }
}

fn round_trip(source: &Source) {
    let bytes = source.to_compact();
    assert_eq!(&Source::from_compact(&bytes).unwrap(), source);
}

#[test]
fn plain_with_one_size_round_trips() {
    let source = plain(
        (0..50)
            .map(|i| segment(&format!("{i}@x"), 716_800))
            .collect(),
    );
    round_trip(&source);
}

#[test]
fn other_sizes_begins_and_alternates_round_trip() {
    let mut segments: Vec<Segment> = (0..10).map(|i| segment(&format!("a{i}@x"), 700)).collect();
    segments[0].begin = Some(1);
    segments[3].size = 12;
    segments[3].begin = Some(2101);
    segments[9].size = 5;
    segments[5].alternates = vec!["alt1@y".into(), "alt2@y".into()];
    segments[7].message_id = String::new(); // an article the NZB never listed
    round_trip(&plain(segments));
}

#[test]
fn empty_layout_round_trips() {
    round_trip(&plain(Vec::new()));
}

#[test]
fn member_with_crypt_round_trips() {
    let volume = |tag: &str| {
        Arc::new(
            Layout::new(
                (0..4)
                    .map(|i| segment(&format!("{tag}{i}@v"), 100))
                    .collect(),
            )
            .unwrap(),
        )
    };
    let source = Source::Member {
        volumes: vec![volume("a"), volume("b")],
        member: Member {
            parts: vec![
                Part {
                    volume: 0,
                    data: 10..400,
                },
                Part {
                    volume: 1,
                    data: 0..250,
                },
            ],
            crypt: Some(Crypt {
                key: Key::Aes256([7; 32]),
                iv: [3; 16],
                size: 630,
            }),
        },
    };
    round_trip(&source);
}

#[test]
fn compact_is_far_smaller_than_json() {
    let source = plain(
        (0..1000)
            .map(|i| {
                segment(
                    &format!("k6ymL3JRqFGnegmFTfXqxwv6zmH{i:05}@Pr1vsWOf.4AD"),
                    716_800,
                )
            })
            .collect(),
    );
    let json = source.to_json().unwrap().len();
    let compact = source.to_compact().len();
    assert!(compact * 10 < json * 6, "compact {compact} vs json {json}");
}

#[test]
fn every_truncation_is_an_error() {
    let mut segments: Vec<Segment> = (0..6).map(|i| segment(&format!("t{i}@x"), 64)).collect();
    segments[2].size = 9;
    segments[4].begin = Some(77);
    segments[1].alternates = vec!["z@x".into()];
    let bytes = plain(segments).to_compact();
    for len in 0..bytes.len() {
        assert!(
            Source::from_compact(&bytes[..len]).is_err(),
            "prefix of {len} bytes read"
        );
    }
}

#[test]
fn wrong_version_kind_and_trailing_bytes_are_refused() {
    let mut bytes = plain(vec![segment("a@x", 5)]).to_compact();
    let good = bytes.clone();
    bytes[0] = 99;
    assert_eq!(Source::from_compact(&bytes), Err(CompactError::Version(99)));
    bytes = good.clone();
    bytes[1] = 9;
    assert_eq!(Source::from_compact(&bytes), Err(CompactError::Kind(9)));
    bytes = good;
    bytes.push(0);
    assert_eq!(Source::from_compact(&bytes), Err(CompactError::Trailing(1)));
}

#[test]
fn a_huge_count_is_refused_without_allocating() {
    // version, plain, count = u64::MAX.
    let mut bytes = vec![super::COMPACT_VERSION, 0];
    bytes.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]);
    assert_eq!(Source::from_compact(&bytes), Err(CompactError::Truncated));
}

#[test]
fn a_value_for_a_missing_article_is_refused() {
    // version, plain, 1 article, usual 5, id "a", sizes: 1 entry at gap 3.
    let bytes = vec![super::COMPACT_VERSION, 0, 1, 5, 1, b'a', 1, 3, 9, 0, 0];
    assert_eq!(
        Source::from_compact(&bytes),
        Err(CompactError::Invalid("value for a missing article"))
    );
}

#[test]
fn a_member_part_past_its_volumes_is_refused() {
    let source = Source::Member {
        volumes: vec![Arc::new(Layout::new(vec![segment("v@x", 10)]).unwrap())],
        member: Member {
            parts: vec![Part {
                volume: 1,
                data: 0..5,
            }],
            crypt: None,
        },
    };
    assert_eq!(
        Source::from_compact(&source.to_compact()),
        Err(CompactError::Invalid("member part names a missing volume"))
    );
}

/// Every `.kownip-stream` marker under `KOWNIP_MARKER_DIR` (the dev library): its source
/// reads back equal from the compact form. `cargo test -p moss-usenet real_markers --
/// --ignored` with the variable set.
#[test]
#[ignore = "needs KOWNIP_MARKER_DIR"]
fn real_markers_round_trip() {
    let dir = std::env::var("KOWNIP_MARKER_DIR").expect("KOWNIP_MARKER_DIR");
    let mut stack = vec![std::path::PathBuf::from(dir)];
    let (mut files, mut json_bytes, mut compact_bytes) = (0, 0, 0);
    while let Some(path) = stack.pop() {
        for entry in std::fs::read_dir(&path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if !path.to_string_lossy().ends_with(".kownip-stream") {
                continue;
            }
            let marker: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let Some(layout) = marker.get("layout").and_then(|v| v.as_str()) else {
                continue; // a torrent marker
            };
            let source = Source::from_json(layout).unwrap();
            let compact = source.to_compact();
            assert_eq!(
                Source::from_compact(&compact).unwrap(),
                source,
                "{}",
                path.display()
            );
            files += 1;
            json_bytes += layout.len();
            compact_bytes += compact.len();
        }
    }
    assert!(files > 0, "no Usenet markers found");
    eprintln!("{files} markers: layout JSON {json_bytes} bytes, compact {compact_bytes} bytes");
}
