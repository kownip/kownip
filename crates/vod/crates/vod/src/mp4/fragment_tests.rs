use super::*;
use crate::media;

// TestMultiTrackSkipsEmptyTraf from internal/mp4/empty_traf_test.go.
#[test]
fn multi_track_skips_empty_traf() {
    let audio = media::Frame {
        size: 16,
        duration: 960,
        ..Default::default()
    };
    let video = media::Frame {
        size: 32,
        duration: 3000,
        key_frame: 1,
        ..Default::default()
    };
    for (vf, af, track, bytes) in [
        (vec![], vec![audio.clone()], 2u32, 16u64),
        (vec![video.clone()], vec![], 1, 32),
    ] {
        let p = FragmentParams {
            segment_index: 4,
            version: 1,
            tracks: vec![
                FragmentTrack {
                    info: media::MediaInfo {
                        media_type: media::MediaType::Video,
                        timescale: 90000,
                        video: Some(Box::default()),
                        ..Default::default()
                    },
                    frames: vf,
                    earliest_presentation_time: 1080000,
                    ..Default::default()
                },
                FragmentTrack {
                    info: media::MediaInfo {
                        media_type: media::MediaType::Audio,
                        timescale: 48000,
                        audio: Some(Box::default()),
                        ..Default::default()
                    },
                    frames: af,
                    earliest_presentation_time: 1080960,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (header, mdat) = build_fragment_header(&p).unwrap();
        let mut top = Vec::new();
        walk_atoms(&header, 0, false, |a| {
            top.push(*a);
            Ok(())
        })
        .unwrap();
        let moof = top[0];
        assert!(moof.is(b"moof"));
        let moof_size = moof.size as usize + moof.hdr_size;
        let trafs: Vec<_> = child_atoms(&header, &moof)
            .unwrap()
            .into_iter()
            .filter(|a| a.is(b"traf"))
            .collect();
        assert_eq!(trafs.len(), 1);
        let children = child_atoms(&header, &trafs[0]).unwrap();
        let tfhd = children
            .iter()
            .find(|a| a.is(b"tfhd"))
            .unwrap()
            .payload(&header);
        assert_eq!(be32(&tfhd[4..]), track);
        let truns: Vec<_> = children.iter().filter(|a| a.is(b"trun")).collect();
        assert_eq!(truns.len(), 1);
        let trun = truns[0].payload(&header);
        assert_eq!(be32(&trun[4..]), 1);
        assert_eq!(be32(&trun[8..]), (moof_size + 8) as u32);
        assert_eq!(mdat, 8 + bytes);
        assert_eq!(header.len(), moof_size + 8);
        assert_eq!(&header[header.len() - 4..], b"mdat");
        assert_eq!(be32(&header[header.len() - 8..]) as u64, mdat);
    }
    let p = FragmentParams {
        tracks: vec![
            FragmentTrack {
                frames: vec![video],
                ..Default::default()
            },
            FragmentTrack {
                frames: vec![audio],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let (header, _) = build_fragment_header(&p).unwrap();
    let mut top = Vec::new();
    walk_atoms(&header, 0, false, |a| {
        top.push(*a);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        child_atoms(&header, &top[0])
            .unwrap()
            .iter()
            .filter(|a| a.is(b"traf"))
            .count(),
        2
    );
}
