use super::*;

// TestBoxWalker from internal/mp4/edge_test.go.
#[test]
fn box_walker() {
    let mut extended = vec![0u8; 24];
    extended[..4].copy_from_slice(&1u32.to_be_bytes());
    extended[4..8].copy_from_slice(b"mdat");
    extended[8..16].copy_from_slice(&24u64.to_be_bytes());
    let mut got = Vec::new();
    walk_atoms(&extended, 0, true, |a| {
        got.push(*a);
        Ok(())
    })
    .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].hdr_size, 16);
    assert_eq!(got[0].payload(&extended).len(), 8);

    let mut to_eof = vec![0u8; 32];
    to_eof[..4].copy_from_slice(&32u32.to_be_bytes());
    to_eof[4..8].copy_from_slice(b"ftyp");
    to_eof.extend_from_slice(b"\0\0\0\0mdat\x01\x02\x03");
    let mut names = Vec::new();
    walk_atoms(&to_eof, 0, false, |a| {
        names.push(a.name);
        Ok(())
    })
    .unwrap();
    assert_eq!(names.len(), 2);
    assert_eq!(&names[1], b"mdat");

    let short = b"\0\0\0\x07moov";
    for validate in [true, false] {
        assert!(walk_atoms(short, 0, validate, |_| Ok(()))
            .unwrap_err()
            .is(&ERR_BAD_DATA));
    }
    let overflow = b"\0\0\0\x64ftyp";
    let mut fired = false;
    walk_atoms(overflow, 0, false, |_| {
        fired = true;
        Ok(())
    })
    .unwrap();
    assert!(fired);
    assert!(walk_atoms(overflow, 0, true, |_| Ok(()))
        .unwrap_err()
        .is(&ERR_BAD_DATA));
}

// TestInterfaceSeats from internal/mp4/edge_test.go; Rust references cannot be nil.
#[test]
fn interface_seats() {
    use crate::media::{self, Demuxer as _};
    struct Other;
    impl media::BaseMetadata for Other {
        fn tracks(&self) -> Vec<media::Track> {
            vec![]
        }
        fn duration_and_timescale(&self) -> (u64, u32) {
            (0, 0)
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }
    struct Seg;
    impl media::SegmenterConf for Seg {
        fn align_to_key_frames(&self) -> bool {
            false
        }
        fn parse_type(&self) -> u32 {
            0
        }
    }
    struct Cache;
    impl media::ReadCacheState for Cache {
        fn reset(&mut self) {}
    }
    let d = Demuxer;
    assert_eq!(d.id(), media::FormatId::MP4);
    assert!(d
        .parse_metadata(&media::ParseParams::default(), vec![vec![]])
        .err()
        .unwrap()
        .is(&ERR_BAD_DATA));
    let (_, _, result) = d.read_frames(
        &media::ParseParams::default(),
        &Other,
        &Seg,
        &mut Cache,
        None,
    );
    assert!(result.is_err());
}
