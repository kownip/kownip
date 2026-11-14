use super::{frames::*, reader::*, *};
use crate::media::{self, MetadataReader as _};
fn params() -> media::ParseParams {
    media::ParseParams {
        codecs_mask: u64::MAX,
        ..Default::default()
    }
}
fn corpus(name: &str) -> Vec<u8> {
    let root = std::env::var_os("VOD_TEST_CORPUS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/files")
        });
    std::fs::read(root.join(name)).unwrap()
}
// TestUnknownSegmentSizeRunsToEOF, TestNoCuesMissingCuesSectionAlone,
// and TestNoCuesReadMetadataNeedsFileSize.
#[test]
fn layout_metadata_and_file_size() {
    let data = corpus("avc_aac_nocues.mkv");
    let layout = get_file_layout(&data).unwrap();
    assert_eq!(
        layout.segment_size,
        data.len() as u64 - layout.position_reference
    );
    assert_eq!(
        layout.positions.iter().map(|p| p.id).collect::<Vec<_>>(),
        vec![ID_INFO, ID_TRACKS]
    );
    let known = corpus("avc_aac.mkv");
    let kl = get_file_layout(&known).unwrap();
    assert_eq!(kl.segment_size, known.len() as u64 - kl.position_reference);
    assert_eq!(kl.positions.len(), 3);
    let parts = metadata_parts(&data, &layout, u64::MAX).unwrap();
    assert!(parts[SECTION_CUES].is_empty());
    let md = parse_metadata(&params(), &parts, &SourceTags::default()).unwrap();
    assert!(md.duration_unknown);
    assert!(md.cues.is_empty());
    assert_eq!(md.tracks.len(), 2);
    let head = &data[..65536];
    let mut reader = super::MetadataReader::new(head, u64::MAX).unwrap();
    reader.set_file_size(data.len() as i64);
    let (parts, _, status) = reader.read_metadata(0, head);
    status.unwrap();
    assert!(!parts[SECTION_INFO].is_empty() && !parts[SECTION_TRACKS].is_empty());
}
// TestNoCuesParsesLikeKnownCues and TestNoCuesDurationDerivedFromFrames.
#[test]
fn equivalence_and_derived_duration() {
    let no = corpus("avc_aac_nocues.mkv");
    let known = corpus("avc_aac.mkv");
    let got = parse_all_impl(&no, &params(), &SourceTags::default()).unwrap();
    let want = parse_all_impl(&known, &params(), &SourceTags::default()).unwrap();
    assert_eq!(got.tracks.len(), want.tracks.len());
    for (g, w) in got.tracks.iter().zip(&want.tracks) {
        assert_eq!(
            (
                g.index,
                g.media_info.media_type,
                g.media_info.codec_id,
                g.media_info.track_id,
                g.media_info.timescale
            ),
            (
                w.index,
                w.media_info.media_type,
                w.media_info.codec_id,
                w.media_info.track_id,
                w.media_info.timescale
            )
        );
        assert_eq!(g.media_info.extra_data, w.media_info.extra_data);
        assert_eq!(g.media_info.video, w.media_info.video);
        assert_eq!(g.media_info.audio, w.media_info.audio);
        assert_eq!(
            (
                g.frame_count,
                g.key_frame_count,
                g.total_frames_size,
                g.total_frames_duration,
                g.first_frame_time_offset
            ),
            (
                w.frame_count,
                w.key_frame_count,
                w.total_frames_size,
                w.total_frames_duration,
                w.first_frame_time_offset
            )
        );
        assert_eq!(g.frames.len(), w.frames.len());
        for (a, b) in g.frames.iter().zip(&w.frames) {
            assert_eq!(
                (a.size, a.duration, a.key_frame, a.pts_delay),
                (b.size, b.duration, b.key_frame, b.pts_delay)
            );
            assert_eq!(
                &no[a.offset as usize..(a.offset + a.size as u64) as usize],
                &known[b.offset as usize..(b.offset + b.size as u64) as usize]
            );
        }
        assert_eq!(
            g.frames.iter().map(|f| f.duration as u64).sum::<u64>(),
            g.total_frames_duration
        );
        assert_eq!(
            (g.media_info.duration, g.media_info.full_duration),
            (got.duration, got.duration)
        );
        assert_eq!(
            g.media_info.duration_millis,
            media::rescale_time(got.duration, got.timescale, 1000) as u32
        );
    }
    let max = got
        .tracks
        .iter()
        .map(|t| t.first_frame_time_offset + t.total_frames_duration)
        .max()
        .unwrap();
    assert_eq!(got.duration, max);
    assert_ne!(got.duration, 0);
    let ms = got.duration as f64 * 1000.0 / got.timescale as f64;
    let normal = want.duration as f64 * 1000.0 / want.timescale as f64;
    assert!((ms - normal).abs() <= 100.0);
    assert_eq!(got.tracks[0].media_info.duration_millis, (ms + 0.5) as u32);
}
// TestNoCuesTruncatedAndGarbled.
#[test]
fn truncated_and_garbled() {
    let data = corpus("avc_aac_nocues.mkv");
    let check = |buf: &[u8]| {
        let owned = buf.to_vec();
        let (send, recv) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(parse_all(&owned, &params()));
        });
        let result = recv
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("parse hung or panicked");
        if let Err(e) = result {
            assert!(
                e.is(&ERR_BAD_DATA) || e.is(&ERR_BAD_REQUEST) || e.is(&crate::ebml::ERR_BAD_DATA),
                "{e}"
            );
            assert!(!e.to_string().contains("segment size is unknown"));
        }
    };
    for pct in [1, 10, 25, 50, 75, 90, 99] {
        check(&data[..data.len() * pct / 100]);
    }
    for off in [
        0x00,
        0x04,
        0x2f,
        0x34,
        0x73,
        0xa1,
        0xda,
        0xe6,
        0x120,
        0x1fb,
        0x293,
        0x300,
        data.len() - 1,
    ] {
        let mut b = data.clone();
        b[off] ^= 0xff;
        check(&b);
    }
}
// FuzzMKV's two checked-in Go seeds are the 8 KiB and 64 KiB fixture heads.
#[test]
fn fuzz_mkv_checked_in_seeds() {
    let data = corpus("avc_aac.mkv");
    let mut p = params();
    p.max_frame_count = media::DEFAULT_MAX_FRAME_COUNT;
    for len in [8192, 65536] {
        let input = &data[..len];
        match parse_all_impl(input, &p, &SourceTags::default()) {
            Err(e) => assert!(
                e.is(&ERR_BAD_DATA) || e.is(&ERR_BAD_REQUEST) || e.is(&crate::ebml::ERR_BAD_DATA),
                "{e}"
            ),
            Ok(md) => {
                for t in &md.tracks {
                    for f in &t.frames {
                        assert!(!media::frame_size_exceeded(f.size));
                        assert!(f.offset + f.size as u64 <= input.len() as u64);
                        assert!(
                            f.offset >= md.read_offset
                                && f.offset + f.size as u64
                                    <= md.read_offset + md.frame_window.len() as u64
                        );
                    }
                }
            }
        }
    }
}
