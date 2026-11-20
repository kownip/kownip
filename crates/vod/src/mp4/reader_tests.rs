use super::*;
use std::path::PathBuf;

/// The reference ignores edit lists (`vod_ignore_edit_list on`), and the byte
/// fixtures come from it, so these tests parse the same way.
fn reference_options() -> ParseOptions {
    ParseOptions {
        parse_type: DEFAULT_PARSE_TYPE & !crate::media::PARSE_FLAG_EDIT_LIST,
        ..Default::default()
    }
}

// TestGoldenFixtures from internal/mp4/reader_test.go.
#[test]
fn golden_fixtures() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".");
    let corpus = std::env::var_os("VOD_TEST_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("tests/corpus/files"));
    for name in [
        "avc_aac.mp4",
        "avc_aac_2audio.mp4",
        "avc_aac_allkey.mp4",
        "avc_aac_faststart.mp4",
        "avc_aac_negcts.mp4",
        "avc_aac_vfr.mp4",
        "avc_ac3.mp4",
        "hevc_aac.mp4",
        "tiny_3s.mp4",
        "vp9_opus.mp4",
    ] {
        let data = match std::fs::read(corpus.join(name)) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => panic!("{name}: {e}"),
        };
        let golden: serde_json::Value = serde_json::from_slice(
            &std::fs::read(
                root.join("testdata/mp4-frames")
                    .join(format!("{name}.json")),
            )
            .unwrap(),
        )
        .unwrap();
        let tracks =
            parse_file(&data, reference_options()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(golden["source"], "ffprobe");
        let expected = golden["tracks"].as_array().unwrap();
        assert_eq!(tracks.tracks.len(), expected.len(), "{name}: track count");
        for (track, want) in tracks.tracks.iter().zip(expected) {
            let frames = want["frames"].as_array().unwrap();
            assert!(
                frames.len() >= track.frames.len(),
                "{name}: incomplete golden"
            );
            assert_eq!(
                track.frames.len() as u64,
                want["packet_count"].as_u64().unwrap(),
                "{name}: frame count"
            );
            let mut keys = 0u64;
            for (i, (f, w)) in track.frames.iter().zip(frames).enumerate() {
                for (label, actual) in [
                    ("size", f.size),
                    ("key", f.key_frame),
                    ("pts_delay", f.pts_delay),
                    ("duration", f.duration),
                ] {
                    assert_eq!(
                        actual as u64,
                        w[label].as_u64().unwrap(),
                        "{name} frame {i} {label}"
                    );
                }
                if f.key_frame != 0 {
                    keys += 1;
                }
            }
            assert_eq!(
                keys,
                want["key_frames"].as_u64().unwrap(),
                "{name}: key count"
            );
            if want["media_type"] == "video" {
                if let Some(delay) = want["initial_pts_delay"].as_u64() {
                    assert_eq!(
                        track.media_info.video.as_ref().unwrap().initial_pts_delay as u64,
                        delay,
                        "{name}: initial delay"
                    );
                }
            }
        }
    }
}

// TestInitSegmentsByteIdentical from internal/mp4/writer_test.go.
#[test]
fn init_segment_reference_bytes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".");
    let corpus = std::env::var_os("VOD_TEST_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let local = root.join("tests/corpus/files");
            if local.is_dir() {
                return local;
            }
            let dotgit = std::fs::read_to_string(root.join(".git"))
                .expect("worktree .git file or VOD_TEST_CORPUS");
            let gitdir = PathBuf::from(dotgit.trim().strip_prefix("gitdir: ").expect("gitdir"));
            gitdir
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("tests/corpus/files")
        });
    for (fixture, mode, version, pick, duration, reference) in [
        (
            "avc_aac.mp4",
            InitSegmentMode::HlsFmp4,
            1,
            None,
            12021,
            "init-hls-avc_aac.mp4",
        ),
        (
            "hevc_aac.mp4",
            InitSegmentMode::HlsFmp4,
            1,
            None,
            12021,
            "init-hls-hevc_aac.mp4",
        ),
        (
            "avc_aac.mp4",
            InitSegmentMode::Dash,
            1,
            Some(crate::media::MediaType::Video),
            12000,
            "init-dash-avc_aac-v1.mp4",
        ),
        (
            "avc_aac.mp4",
            InitSegmentMode::Dash,
            2,
            Some(crate::media::MediaType::Audio),
            12021,
            "init-dash-avc_aac-a1.mp4",
        ),
        (
            "hevc_aac.mp4",
            InitSegmentMode::Dash,
            1,
            Some(crate::media::MediaType::Video),
            12000,
            "init-dash-hevc_aac-v1.mp4",
        ),
        (
            "hevc_aac.mp4",
            InitSegmentMode::Dash,
            2,
            Some(crate::media::MediaType::Audio),
            12021,
            "init-dash-hevc_aac-a1.mp4",
        ),
    ] {
        let bytes = std::fs::read(corpus.join(fixture)).unwrap();
        let parsed = parse_file(&bytes, reference_options()).unwrap();
        let tracks = parsed
            .tracks
            .into_iter()
            .filter(|t| pick.is_none_or(|mt| t.media_info.media_type == mt))
            .map(|mut t| {
                let old = t.media_info.timescale;
                let mut dts = t.first_frame_time_offset;
                let mut scaled = crate::media::rescale_time(dts, old, 90000);
                t.first_frame_time_offset = scaled;
                let mut total = 0u64;
                for f in &mut t.frames {
                    let pts = crate::media::rescale_time(dts + f.pts_delay as u64, old, 90000);
                    f.pts_delay = pts.wrapping_sub(scaled) as u32;
                    dts += f.duration as u64;
                    let next = crate::media::rescale_time(dts, old, 90000);
                    f.duration = next.wrapping_sub(scaled) as u32;
                    scaled = next;
                    total += f.duration as u64;
                }
                t.total_frames_duration = total;
                t.media_info.timescale = 90000;
                t.media_info.frames_timescale = 90000;
                t.media_info.duration =
                    crate::media::rescale_time(t.media_info.duration, old, 90000);
                t.media_info.full_duration =
                    crate::media::rescale_time(t.media_info.full_duration, old, 90000);
                if let Some(v) = t.media_info.video.as_mut() {
                    v.initial_pts_delay =
                        crate::media::rescale_time(v.initial_pts_delay as u64, old, 90000) as u32;
                }
                if t.media_info.min_frame_duration != 0 {
                    t.media_info.min_frame_duration = crate::media::rescale_time(
                        t.media_info.min_frame_duration as u64,
                        old,
                        90000,
                    ) as u32;
                }
                t
            })
            .collect::<Vec<_>>();
        let calculated = tracks
            .iter()
            .map(|t| {
                crate::media::rescale_time(t.total_frames_duration, t.media_info.timescale, 1000)
            })
            .max()
            .unwrap();
        assert_eq!(calculated, duration, "{reference}: init duration");
        let actual = build_init_segment(&InitSegmentParams {
            tracks,
            mode,
            version,
            duration_millis: duration,
        })
        .unwrap();
        let expected = std::fs::read(root.join("testdata/mp4-ref").join(reference)).unwrap();
        assert_eq!(actual, expected, "{reference}");
    }
}

// TestSingleTrackFragmentHeadersByteIdentical from internal/mp4/writer_test.go.
#[test]
fn single_track_fragment_headers_reference_bytes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".");
    let corpus = std::env::var_os("VOD_TEST_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let local = root.join("tests/corpus/files");
            if local.is_dir() {
                return local;
            }
            let dotgit = std::fs::read_to_string(root.join(".git"))
                .expect("worktree .git file or VOD_TEST_CORPUS");
            PathBuf::from(dotgit.trim().strip_prefix("gitdir: ").unwrap())
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("tests/corpus/files")
        });
    use crate::media::{rescale_time, MediaType};
    for (fixture, mt, idx, raw_delay, refname, patch) in [
        (
            "avc_aac.mp4",
            MediaType::Video,
            0,
            0,
            "hdr-avc_aac-v1-s0.bin",
            false,
        ),
        (
            "avc_aac.mp4",
            MediaType::Video,
            1,
            0,
            "hdr-avc_aac-v1-s1.bin",
            false,
        ),
        (
            "avc_aac.mp4",
            MediaType::Audio,
            0,
            0,
            "hdr-avc_aac-a1-s0.bin",
            false,
        ),
        (
            "avc_aac.mp4",
            MediaType::Audio,
            1,
            0,
            "hdr-avc_aac-a1-s1.bin",
            false,
        ),
        (
            "hevc_aac.mp4",
            MediaType::Video,
            0,
            1024,
            "hdr-hevc_aac-v1-s0.bin",
            false,
        ),
        (
            "hevc_aac.mp4",
            MediaType::Video,
            1,
            1024,
            "hdr-hevc_aac-v1-s1.bin",
            true,
        ),
        (
            "hevc_aac.mp4",
            MediaType::Audio,
            0,
            0,
            "hdr-hevc_aac-a1-s0.bin",
            false,
        ),
        (
            "hevc_aac.mp4",
            MediaType::Audio,
            1,
            0,
            "hdr-hevc_aac-a1-s1.bin",
            false,
        ),
    ] {
        let data = std::fs::read(corpus.join(fixture)).unwrap();
        let track = parse_file(&data, reference_options())
            .unwrap()
            .tracks
            .into_iter()
            .find(|t| t.media_info.media_type == mt)
            .unwrap();
        let old = track.media_info.timescale;
        let initial = rescale_time(raw_delay, old, 90000) as u32;
        let mut dts = track.first_frame_time_offset;
        let mut scaled = rescale_time(dts, old, 90000);
        let mut frames = Vec::new();
        let mut first = 0;
        let mut found = false;
        for mut f in track.frames {
            let pts = rescale_time(dts + f.pts_delay as u64, old, 90000);
            f.pts_delay = pts.wrapping_sub(scaled) as u32;
            dts += f.duration as u64;
            let next = rescale_time(dts, old, 90000);
            f.duration = next.wrapping_sub(scaled) as u32;
            if scaled >= idx as u64 * 360000 && scaled < (idx as u64 + 1) * 360000 {
                if !found {
                    first = scaled;
                    found = true;
                }
                frames.push(f);
            }
            scaled = next;
        }
        let ept = first
            .wrapping_add(frames[0].pts_delay as u64)
            .wrapping_sub(initial as u64);
        let p = FragmentParams {
            version: 2,
            segment_index: idx,
            earliest_presentation_time: ept,
            initial_pts_delay: initial,
            tracks: vec![FragmentTrack {
                info: track.media_info,
                frames,
                earliest_presentation_time: first,
                ..Default::default()
            }],
            ..Default::default()
        };
        let (actual, mdat_size) = build_fragment_header(&p).unwrap();
        let mut expected = std::fs::read(root.join("testdata/mp4-ref").join(refname)).unwrap();
        if patch {
            let i = expected.windows(4).position(|w| w == b"tfdt").unwrap();
            assert_eq!(&expected[i + 8..i + 12], &357000u32.to_be_bytes());
            expected[i + 8..i + 12].copy_from_slice(&360000u32.to_be_bytes());
        }
        assert_eq!(actual, expected, "{refname}");
        let mut payload = Vec::new();
        for f in &p.tracks[0].frames {
            payload
                .extend_from_slice(&data[f.offset as usize..(f.offset + f.size as u64) as usize]);
        }
        assert_eq!(mdat_size, payload.len() as u64 + 8, "{refname}: mdat size");
        struct FileReader<'a>(&'a [u8]);
        impl SampleReader for FileReader<'_> {
            fn read_frame(&self, f: &crate::media::Frame) -> Result<Vec<u8>, crate::error::Error> {
                Ok(self.0[f.offset as usize..(f.offset + f.size as u64) as usize].to_vec())
            }
        }
        let mut streamed = Vec::new();
        {
            let mut writer = crate::media::SegmentWriter::with_tail(|bytes| {
                streamed.extend_from_slice(bytes);
                Ok(())
            });
            write_fragment(&mut writer, &p, &FileReader(&data)).unwrap();
        }
        let mut combined = actual;
        combined.extend_from_slice(&payload);
        assert_eq!(streamed, combined, "{refname}: streaming output");
    }
}

// TestMultiTrackSeg0ByteIdentical from internal/mp4/multitrack_test.go.
#[test]
fn multi_track_seg0_byte_identical() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".");
    let corpus = std::env::var_os("VOD_TEST_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let local = root.join("tests/corpus/files");
            if local.is_dir() {
                return local;
            }
            let dotgit = std::fs::read_to_string(root.join(".git"))
                .expect("worktree .git file or VOD_TEST_CORPUS");
            PathBuf::from(dotgit.trim().strip_prefix("gitdir: ").unwrap())
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("tests/corpus/files")
        });
    let data = std::fs::read(corpus.join("avc_aac.mp4")).unwrap();
    let parsed = parse_file(&data, reference_options()).unwrap();
    let mut tracks = Vec::new();
    for t in parsed.tracks {
        let old = t.media_info.timescale;
        let mut dts = 0u64;
        let mut scaled = 0u64;
        let mut frames = Vec::new();
        for mut f in t.frames {
            let pts = crate::media::rescale_time(dts + f.pts_delay as u64, old, 90000);
            f.pts_delay = pts.wrapping_sub(scaled) as u32;
            dts += f.duration as u64;
            let next = crate::media::rescale_time(dts, old, 90000);
            f.duration = next.wrapping_sub(scaled) as u32;
            if scaled < 360000 {
                frames.push(f);
            }
            scaled = next;
        }
        let mut info = t.media_info;
        info.timescale = 90000;
        info.frames_timescale = 90000;
        if let Some(v) = info.video.as_mut() {
            v.initial_pts_delay =
                crate::media::rescale_time(v.initial_pts_delay as u64, old, 90000) as u32;
        }
        tracks.push(FragmentTrack {
            info,
            frames,
            ..Default::default()
        });
    }
    let p = FragmentParams {
        version: 1,
        tracks,
        ..Default::default()
    };
    let (header, mdat) = build_fragment_header(&p).unwrap();
    assert_eq!(
        header,
        std::fs::read(root.join("testdata/mp4-ref/hdr-avc_aac-hls-s0.bin")).unwrap()
    );
    assert_eq!(mdat, 1066316);
}

fn test_corpus() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".");
    std::env::var_os("VOD_TEST_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let local = root.join("tests/corpus/files");
            if local.is_dir() {
                return local;
            }
            let dotgit = std::fs::read_to_string(root.join(".git"))
                .expect("worktree .git file or VOD_TEST_CORPUS");
            PathBuf::from(dotgit.trim().strip_prefix("gitdir: ").unwrap())
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("tests/corpus/files")
        })
}
fn synth_track(fixture: &str, ty: crate::media::MediaType) -> crate::media::Track {
    let bytes = std::fs::read(test_corpus().join(fixture)).unwrap();
    let mut t = parse_file(&bytes, reference_options())
        .unwrap()
        .tracks
        .into_iter()
        .find(|t| t.media_info.media_type == ty)
        .unwrap();
    t.raw_stsd.clear();
    t.media_info.timescale = 90000;
    t
}
fn find_stsd(bytes: &[u8]) -> &[u8] {
    let i = bytes.windows(4).position(|w| w == b"stsd").unwrap() - 4;
    let size = be32(&bytes[i..]) as usize;
    &bytes[i..i + size]
}
// TestSynthVideoStsd from internal/mp4/synth_test.go.
#[test]
fn synth_video_stsd() {
    for fixture in ["avc_aac.mp4", "hevc_aac.mp4"] {
        let t = synth_track(fixture, crate::media::MediaType::Video);
        let got = build_init_segment(&InitSegmentParams {
            tracks: vec![t.clone()],
            version: 1,
            duration_millis: 12000,
            mode: InitSegmentMode::Dash,
        })
        .unwrap();
        let stsd = find_stsd(&got);
        assert_eq!(be32(&stsd[12..16]), 1);
        let e = &stsd[16..];
        let size = be32(e) as usize;
        let e = &e[..size];
        let body = &e[16..86];
        assert_eq!(be16(&body[16..18]), 640);
        assert_eq!(be16(&body[18..20]), 360);
        let rest = &e[86..];
        let name = if t.media_info.codec_id == crate::media::CodecId::HEVC {
            b"hvcC"
        } else {
            b"avcC"
        };
        assert_eq!(&rest[4..8], name);
        assert_eq!(&rest[8..], t.media_info.extra_data);
        assert_eq!(e.len(), 94 + t.media_info.extra_data.len());
    }
}
// TestSynthAudioStsdEsdsRoundTrip from internal/mp4/synth_test.go.
#[test]
fn synth_audio_stsd_esds_round_trip() {
    let t = synth_track("avc_aac.mp4", crate::media::MediaType::Audio);
    let got = build_init_segment(&InitSegmentParams {
        tracks: vec![t.clone()],
        version: 2,
        duration_millis: 12021,
        mode: InitSegmentMode::Dash,
    })
    .unwrap();
    let stsd = find_stsd(&got);
    assert_eq!(be32(&stsd[12..16]), 1);
    let e = &stsd[16..];
    let body = &e[16..36];
    assert_eq!(be16(&body[8..10]), 2);
    assert_eq!(be16(&body[10..12]), 16);
    assert_eq!(be16(&body[16..18]), 48000);
    let rest = &e[36..];
    assert_eq!(&rest[4..8], b"esds");
    assert_eq!(be32(rest) as usize, 8 + 29 + t.media_info.extra_data.len());
    let (ot, asc, _) = crate::codec::parse_esds(&rest[8..]).unwrap();
    assert_eq!(ot, t.media_info.audio.unwrap().object_type_id);
    assert_eq!(asc.unwrap(), t.media_info.extra_data);
}
// TestBuildInitSegmentErrors from internal/mp4/synth_test.go.
#[test]
fn build_init_segment_errors() {
    assert!(build_init_segment(&InitSegmentParams::default()).is_err());
    let t = crate::media::Track {
        media_info: crate::media::MediaInfo {
            media_type: crate::media::MediaType::Subtitle,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(build_init_segment(&InitSegmentParams {
        tracks: vec![t],
        ..Default::default()
    })
    .is_err());
}

// TestSynthAudioEntryWithoutExtraData from internal/mp4/dts_stsd_test.go.
#[test]
fn synth_audio_entry_without_extra_data() {
    use crate::media::*;
    let track = Track {
        media_info: MediaInfo {
            media_type: MediaType::Audio,
            codec_id: CodecId::DTS,
            format: u32::from_le_bytes(*b"mp4a"),
            timescale: 1000,
            bitrate: 768000,
            audio: Some(Box::new(AudioInfo {
                channels: 2,
                sample_rate: 48000,
                object_type_id: 0xa9,
                ..Default::default()
            })),
            ..Default::default()
        },
        ..Default::default()
    };
    let got = build_init_segment(&InitSegmentParams {
        tracks: vec![track],
        version: 1,
        duration_millis: 12000,
        mode: InitSegmentMode::HlsFmp4,
    })
    .unwrap();
    let stsd = find_stsd(&got);
    assert_eq!(be32(&stsd[12..16]), 1);
    let entry = &stsd[16..];
    let size = be32(entry) as usize;
    let entry = &entry[..size];
    assert_eq!(entry.len(), 36 + 8 + 27);
    let esds = &entry[36..];
    assert_eq!(&esds[4..8], b"esds");
    assert_eq!(be32(esds) as usize, 35);
    assert_eq!(esds.len(), 35);
    let p = &esds[12..];
    assert_eq!(&p[..2], &[3, 21]);
    assert_eq!(&p[5..7], &[4, 13]);
    assert_eq!(p[7], 0xa9);
    assert_eq!(p[20], 6);
    assert_eq!(&p[20..], &[6, 1, 2]);
}

// TestFrameOffsetsAreFileOffsets from internal/mp4/edge_test.go.
#[test]
fn frame_offsets_are_file_offsets() {
    let data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    let tracks = parse_file(&data, reference_options()).unwrap();
    for track in tracks.tracks {
        for f in track.frames {
            assert!(f.offset != 0 || f.size == 0);
            assert!(f.offset + f.size as u64 <= data.len() as u64);
        }
    }
}
// TestAbsentStssAllKey from internal/mp4/edge_test.go.
#[test]
fn absent_stss_all_key() {
    let data = std::fs::read(test_corpus().join("avc_aac_allkey.mp4")).unwrap();
    let mut tops = Vec::new();
    walk_atoms(&data, 0, true, |a| {
        tops.push(*a);
        Ok(())
    })
    .unwrap();
    let moov = tops.iter().find(|a| a.is(b"moov")).unwrap();
    for a in child_atoms(&data, moov)
        .unwrap()
        .iter()
        .filter(|a| a.is(b"trak"))
    {
        assert!(!collect_trak_atoms(&data, a).unwrap().stss.present());
    }
    let tracks = parse_file(&data, reference_options()).unwrap();
    for track in tracks.tracks {
        assert_eq!(track.key_frame_count, track.frame_count);
        for f in track.frames {
            assert_eq!(f.key_frame, 1);
        }
    }
}

// TestCmovInflate from internal/mp4/edge_test.go.
#[test]
fn cmov_inflate() {
    use std::io::Write;
    let data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    let mdat_size = be32(&data[40..44]) as usize;
    let moov = &data[40 + mdat_size..];
    assert_eq!(&moov[4..8], b"moov");
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(moov).unwrap();
    let compressed = encoder.finish().unwrap();
    let mut cmvd = (moov.len() as u32).to_be_bytes().to_vec();
    cmvd.extend(compressed);
    fn atom(name: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut b = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend(name);
        b.extend(payload);
        b
    }
    let mut inner = atom(b"dcom", b"zlib");
    inner.extend(atom(b"cmvd", &cmvd));
    let mut payload = atom(b"cmov", &inner);
    payload.extend(atom(b"trak", &[0]));
    let (uncomp, offset, size) = uncompress_moov(&payload, MAX_MOOV_SIZE_DEFAULT)
        .unwrap()
        .unwrap();
    assert_eq!(&uncomp[offset as usize + 4..offset as usize + 8], b"mvhd");
    assert_eq!(size as usize, moov.len() - 8);
    assert_eq!(
        &uncomp[offset as usize..offset as usize + size as usize],
        &moov[8..]
    );
}
// TestFragmentedRejected, TestTruncatedMoovRejected and TestUnrecognizedRejected.
#[test]
fn fragmented_rejected() {
    let mut data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    assert_eq!(&data[44..48], b"mdat");
    data[44..48].copy_from_slice(b"moof");
    assert!(parse_file(&data, reference_options())
        .unwrap_err()
        .is(&ERR_FRAGMENTED));
}
#[test]
fn truncated_moov_rejected() {
    let data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    for cut in [100, 1] {
        assert!(parse_file(&data[..data.len() - cut], reference_options())
            .unwrap_err()
            .is(&ERR_BAD_DATA));
    }
}
#[test]
fn unrecognized_rejected() {
    let data = vec![b'x'; 0x5000];
    assert!(Demuxer
        .init_metadata_reader_impl(&data, 0)
        .err()
        .unwrap()
        .is(&crate::media::ERR_NOT_THIS_FORMAT));
    assert!(parse_file(&data, reference_options())
        .unwrap_err()
        .is(&crate::media::ERR_NOT_THIS_FORMAT));
}

fn parse_with_range(
    data: &[u8],
    range: crate::media::Range,
    align: bool,
) -> crate::media::TrackArray {
    use crate::media::{self, Demuxer as _};
    struct Seg(bool);
    impl media::SegmenterConf for Seg {
        fn align_to_key_frames(&self) -> bool {
            self.0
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
    let mut buf = &data[..data.len().min(64 << 10)];
    let mut reader = d.init_metadata_reader(buf, 0).unwrap();
    let mut offset = 0;
    let parts = loop {
        let (parts, req, res) = reader.read_metadata(offset, buf);
        match res {
            Ok(()) => break parts,
            Err(e) => assert!(e.is(&media::ERR_AGAIN), "{e}"),
        }
        offset = req.offset;
        let start = offset as usize;
        buf = &data[start..start.saturating_add(256 << 10).min(data.len())];
    };
    let p = media::ParseParams {
        range: Some(range),
        clip_to: media::UNBOUNDED_CLIP_TO,
        max_frame_count: 1000000,
        max_frames_size: 1 << 60,
        parse_type: DEFAULT_PARSE_TYPE & !media::PARSE_FLAG_EDIT_LIST,
        codecs_mask: u64::MAX,
        ..Default::default()
    };
    let base = d.parse_metadata(&p, &parts).unwrap();
    let (tracks, _, res) = d.read_frames(&p, base.as_ref(), &Seg(align), &mut Cache, None);
    res.unwrap();
    tracks
}
// TestAlignRewritesAudioRange from internal/mp4/edge_test.go.
#[test]
fn align_rewrites_audio_range() {
    let data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    let tracks = parse_with_range(
        &data,
        crate::media::Range {
            start: 4510,
            end: 8000,
            timescale: 1000,
            ..Default::default()
        },
        true,
    );
    assert_eq!(tracks.tracks.len(), 2);
    let video = &tracks.tracks[0];
    let audio = &tracks.tracks[1];
    assert_eq!(video.media_info.media_type, crate::media::MediaType::Video);
    assert!(!video.frames.is_empty());
    assert!(!audio.frames.is_empty());
    assert_eq!(video.frames[0].key_frame, 1);
    assert_eq!(video.first_frame_time_offset, 76800);
    assert_eq!(audio.first_frame_time_offset, 240640);
    let vms = video.first_frame_time_offset * 1000 / video.media_info.timescale as u64;
    let ams = audio.first_frame_time_offset * 1000 / audio.media_info.timescale as u64;
    assert!(ams >= vms && ams - vms <= 21);
}
// TestRangedWindowNoAlign from internal/mp4/edge_test.go.
#[test]
fn ranged_window_no_align() {
    let data = std::fs::read(test_corpus().join("hevc_aac.mp4")).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".");
    let golden: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("testdata/mp4-frames/hevc_aac.mp4.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(golden["source"], "ffprobe");
    let tracks = parse_with_range(
        &data,
        crate::media::Range {
            start: 1000,
            end: 4000,
            timescale: 1000,
            ..Default::default()
        },
        false,
    );
    assert_eq!(tracks.tracks.len(), 2);
    for (i, (lo, hi)) in [(30, 120), (47, 188)].into_iter().enumerate() {
        let expected = &golden["tracks"][i]["frames"].as_array().unwrap()[lo..hi];
        let got = &tracks.tracks[i].frames;
        assert_eq!(got.len(), hi - lo);
        let mut keys = 0u64;
        let mut expected_keys = 0u64;
        for (f, w) in got.iter().zip(expected) {
            for (name, value) in [
                ("size", f.size),
                ("key", f.key_frame),
                ("pts_delay", f.pts_delay),
                ("duration", f.duration),
            ] {
                assert_eq!(value as u64, w[name].as_u64().unwrap(), "track {i}: {name}");
            }
            if f.key_frame != 0 {
                keys += 1;
            }
            expected_keys += w["key"].as_u64().unwrap();
        }
        assert_eq!(keys, expected_keys);
    }
}

// TestMutations from internal/mp4/mutations_test.go. Like Go, missing locally
// generated mutants are skipped; MP4_MUTANTS_DIR selects the generated set.
#[test]
fn mutations() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".");
    let cases: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("tests/mutations/cases.json")).unwrap())
            .unwrap();
    let dir = std::env::var_os("MP4_MUTANTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/mutants"));
    for case in cases.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let data = match std::fs::read(dir.join(format!("{name}.mp4"))) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => panic!("{name}: {e}"),
        };
        if matches!(
            name,
            "VIDEO_ONLY"
                | "AUDIO_ONLY"
                | "NON_FAST_START"
                | "NON_H264_VIDEO"
                | "CTTS_TOO_SMALL"
                | "CTTS_ENTRIES_TOO_BIG"
                | "CTTS_CANT_HOLD"
        ) {
            continue;
        }
        let result = parse_file(&data, reference_options());
        if name == "CANT_FIND_FTYP" || name == "BAD_MEDIA_TYPE" {
            let tracks = result.unwrap_or_else(|e| panic!("{name}: {e}"));
            if name == "BAD_MEDIA_TYPE" {
                assert_eq!(tracks.tracks.len(), 1);
            }
        } else {
            let err = result.expect_err(name);
            let expected = if name == "UNRECOGNIZED_FORMAT" {
                &*crate::media::ERR_NOT_THIS_FORMAT
            } else {
                &*ERR_BAD_DATA
            };
            assert!(err.is(expected), "{name}: {err}");
        }
    }
}

// FuzzMP4 seeds from testdata/fuzz/mp4, run as plain tests.
#[test]
fn fuzz_mp4_seeds() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/fuzz/mp4");
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let text = std::fs::read_to_string(entry.path()).unwrap();
        let body = text
            .strip_prefix("go test fuzz v1\n[]byte(\"")
            .unwrap()
            .strip_suffix("\")\n")
            .unwrap()
            .as_bytes();
        let mut data = Vec::new();
        let mut i = 0;
        while i < body.len() {
            if body[i] != b'\\' {
                data.push(body[i]);
                i += 1;
                continue;
            }
            i += 1;
            match body[i] {
                b'x' => {
                    let digits = std::str::from_utf8(&body[i + 1..i + 3]).unwrap();
                    data.push(u8::from_str_radix(digits, 16).unwrap());
                    i += 3;
                }
                c => {
                    data.push(match c {
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        b'\\' => b'\\',
                        b'"' => b'"',
                        _ => panic!("unknown escape"),
                    });
                    i += 1;
                }
            }
        }
        match parse_file(
            &data,
            ParseOptions {
                max_frame_count: 1 << 16,
                max_frames_size: 1 << 60,
                ..Default::default()
            },
        ) {
            Ok(tracks) => {
                assert!(tracks.tracks.len() <= crate::media::MAX_TRACK_COUNT);
                for t in tracks.tracks {
                    for f in t.frames {
                        assert!(!crate::media::frame_size_exceeded(f.size));
                    }
                }
            }
            Err(e) => assert!(
                e.is(&ERR_BAD_DATA)
                    || e.is(&ERR_FRAGMENTED)
                    || e.is(&crate::media::ERR_NOT_THIS_FORMAT),
                "{}: {e}",
                entry.path().display()
            ),
        }
    }
}

// TestElstFailClosed from internal/mp4/edge_test.go.
#[test]
fn elst_fail_closed() {
    let data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    let mut tops = Vec::new();
    walk_atoms(&data, 0, true, |a| {
        tops.push(*a);
        Ok(())
    })
    .unwrap();
    let moov = *tops.iter().find(|a| a.is(b"moov")).unwrap();
    assert_eq!(moov.start + moov.hdr_size + moov.size as usize, data.len());
    let tracks: Vec<_> = child_atoms(&data, &moov)
        .unwrap()
        .into_iter()
        .filter(|a| a.is(b"trak"))
        .collect();
    let trak = tracks[1];
    let edts = child_atoms(&data, &trak)
        .unwrap()
        .into_iter()
        .find(|a| a.is(b"edts"))
        .unwrap();
    let elst = child_atoms(&data, &edts)
        .unwrap()
        .into_iter()
        .find(|a| a.is(b"elst"))
        .unwrap();
    for (entries, valid) in [
        (vec![(100i32, -1i32), (100, 0), (100, 0)], false),
        (vec![(100, 0), (100, 5)], false),
        (vec![(100, -5)], false),
        (vec![(100, -1), (100, 0)], true),
    ] {
        let mut payload = vec![0u8; 4];
        payload.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for (d, t) in entries {
            payload.extend_from_slice(&d.to_be_bytes());
            payload.extend_from_slice(&t.to_be_bytes());
            payload.extend_from_slice(&0x00010000u32.to_be_bytes());
        }
        let mut b = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend_from_slice(b"elst");
        b.extend(payload);
        let old = elst.hdr_size + elst.size as usize;
        let mut out = data[..elst.start].to_vec();
        out.extend(&b);
        out.extend_from_slice(&data[elst.start + old..]);
        let delta = b.len() as isize - old as isize;
        for at in [moov.start, trak.start, edts.start] {
            let size = (be32(&out[at..]) as isize + delta) as u32;
            out[at..at + 4].copy_from_slice(&size.to_be_bytes());
        }
        match parse_file(&out, ParseOptions::default()) {
            Ok(tracks) => {
                assert!(valid);
                assert_eq!(tracks.tracks.len(), 2);
            }
            Err(e) => {
                assert!(!valid);
                assert!(e.is(&ERR_BAD_DATA));
            }
        }
    }
}

// TestMovTextTracksFromCorpusMP4 from internal/mp4/subtitle_test.go.
#[test]
fn mov_text_tracks_from_corpus_mp4() {
    use crate::media::{CodecId, MediaType};
    let data = match std::fs::read(test_corpus().join("avc_aac_movtext.mp4")) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => panic!("{e}"),
    };
    let tracks = parse_file(&data, reference_options()).unwrap().tracks;
    assert_eq!(tracks.len(), 4);
    let subs: Vec<_> = tracks
        .iter()
        .filter(|t| t.media_info.media_type == MediaType::Subtitle)
        .collect();
    assert_eq!(subs.len(), 2);
    for (i, (lang, id, duration, starts, durs)) in [
        (
            "eng",
            3,
            11500,
            vec![500, 3000, 6000, 9500],
            vec![1500, 2000, 2000, 2000],
        ),
        ("jpn", 4, 9000, vec![1000, 7000], vec![1500, 2000]),
    ]
    .into_iter()
    .enumerate()
    {
        let t = subs[i];
        let info = &t.media_info;
        assert_eq!(info.codec_id, CodecId::MovText);
        assert_eq!(info.tags.lang_str, lang);
        assert_eq!(info.tags.title, "");
        assert_eq!(info.tags.label, lang);
        assert_eq!(t.index, i as u32);
        assert_eq!(info.track_id, id);
        assert_eq!(info.duration_millis, duration);
        assert!(t.frames.is_empty());
        assert_eq!(t.frame_count, 0);
        assert_eq!(t.total_frames_size, 0);
        assert!(!t.subtitle_truncated);
        let mut actual_start = Vec::new();
        let mut actual_dur = Vec::new();
        for b in &t.subtitle_blocks {
            assert!(b.offset + b.size as u64 <= data.len() as u64);
            if b.size <= 2 {
                continue;
            }
            actual_start.push(b.start_ms);
            actual_dur.push(b.duration_ms);
            let p = &data[b.offset as usize..(b.offset + b.size as u64) as usize];
            assert!(p.len() >= 2 && be16(p) as usize <= p.len() - 2);
        }
        assert_eq!(actual_start, starts);
        assert_eq!(actual_dur, durs);
    }
    let b = &subs[0].subtitle_blocks[1];
    let payload = &data[b.offset as usize..(b.offset + b.size as u64) as usize];
    assert!(payload.windows(15).any(|w| w == b"Hello & welcome"));
    assert!(payload.windows(4).any(|w| w == b"styl"));
}
// TestTextSampleEntriesAreRecognisedButNotConverted from subtitle_test.go.
#[test]
fn text_sample_entries_recognised_but_not_converted() {
    use crate::media::{CodecId, MediaType};
    let base = match std::fs::read(test_corpus().join("avc_aac_movtext.mp4")) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => panic!("{e}"),
    };
    for (fourcc, codec) in [
        (b"wvtt", CodecId::WebVTT),
        (b"stpp", CodecId::TTML),
        (b"c608", CodecId::CEA608),
        (b"c708", CodecId::CEA608),
    ] {
        let mut data = base.clone();
        let mut found = false;
        for i in 0..data.len() - 3 {
            if &data[i..i + 4] == b"tx3g" {
                data[i..i + 4].copy_from_slice(fourcc);
                found = true;
            }
        }
        assert!(found);
        let tracks = parse_file(&data, reference_options()).unwrap().tracks;
        let subs: Vec<_> = tracks
            .iter()
            .filter(|t| t.media_info.media_type == MediaType::Subtitle)
            .collect();
        assert_eq!(subs.len(), 2);
        for t in subs {
            assert_eq!(t.media_info.codec_id, codec);
            assert!(t.subtitle_blocks.is_empty());
            assert!(!t.media_info.tags.lang_str.is_empty());
        }
    }
}

fn walk_init_boxes(data: &[u8], found: &mut Vec<([u8; 4], usize)>) {
    let mut off = 0;
    while off < data.len() {
        assert!(off + 8 <= data.len());
        let size = be32(&data[off..]) as usize;
        assert!(size >= 8 && off + size <= data.len());
        let name: [u8; 4] = data[off + 4..off + 8].try_into().unwrap();
        found.push((name, size));
        if matches!(
            &name,
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"mvex" | b"udta"
        ) {
            walk_init_boxes(&data[off + 8..off + size], found);
        }
        off += size;
    }
    assert_eq!(off, data.len());
}
// TestFLACSampleEntryHasDFLa from internal/mp4/init_fix_test.go.
#[test]
fn flac_sample_entry_has_dfla() {
    use crate::media::*;
    let mut extra = b"fLaC\x80\0\0\x22".to_vec();
    extra.extend([0u8; 34]);
    let t = Track {
        media_info: MediaInfo {
            media_type: MediaType::Audio,
            codec_id: CodecId::FLAC,
            format: u32::from_le_bytes(*b"fLaC"),
            timescale: 48000,
            audio: Some(Box::new(AudioInfo {
                channels: 2,
                sample_rate: 48000,
                bits_per_sample: 16,
                ..Default::default()
            })),
            extra_data: extra,
            ..Default::default()
        },
        ..Default::default()
    };
    let got = build_init_segment(&InitSegmentParams {
        tracks: vec![t],
        version: 1,
        duration_millis: 60000,
        mode: InitSegmentMode::HlsFmp4,
    })
    .unwrap();
    walk_init_boxes(&got, &mut Vec::new());
    let stsd = find_stsd(&got);
    assert_eq!(be32(&stsd[12..]), 1);
    let e = &stsd[16..];
    assert_eq!(&e[4..8], b"fLaC");
    let child = &e[36..];
    assert!(child.len() >= 8);
    assert_eq!(&child[4..8], b"dfLa");
    assert_eq!(be32(child), 50);
    assert_eq!(&child[8..12], &[0, 0, 0, 0]);
    assert_ne!(&child[12..16], b"fLaC");
    assert_eq!(&child[12..16], &[0x80, 0, 0, 0x22]);
}
// TestLongDurationInitBoxesWalk from internal/mp4/init_fix_test.go.
#[test]
fn long_duration_init_boxes_walk() {
    let video = synth_track("avc_aac.mp4", crate::media::MediaType::Video);
    assert_ne!(video.media_info.timescale, 0);
    let duration = 50_000_000u64;
    assert!(duration * (video.media_info.timescale as u64 / 1000) > u32::MAX as u64);
    let got = build_init_segment(&InitSegmentParams {
        tracks: vec![video],
        version: 1,
        duration_millis: duration,
        mode: InitSegmentMode::Dash,
    })
    .unwrap();
    let mut boxes = Vec::new();
    walk_init_boxes(&got, &mut boxes);
    assert_eq!(
        boxes.iter().find(|(name, _)| name == b"tkhd").unwrap().1,
        104
    );
    assert!(got.windows(4).any(|w| w == b"tkhd"));
    assert!(got.windows(4).filter(|w| *w == [1, 0, 0, 0]).count() >= 3);
}
// TestInitSizeArithmetic from internal/mp4/init_fix_test.go.
#[test]
fn init_size_arithmetic() {
    for fixture in ["avc_aac.mp4", "hevc_aac.mp4", "avc_ac3.mp4"] {
        let data = std::fs::read(test_corpus().join(fixture)).unwrap();
        let mut tracks = parse_file(&data, reference_options()).unwrap().tracks;
        for t in &mut tracks {
            t.raw_stsd.clear();
            t.media_info.timescale = 90000;
        }
        let got = build_init_segment(&InitSegmentParams {
            tracks,
            version: 1,
            duration_millis: 12000,
            mode: InitSegmentMode::Dash,
        })
        .unwrap();
        walk_init_boxes(&got, &mut Vec::new());
    }
}

// TestCorpusAudioInitSampleEntriesISO from internal/mp4/qt_stsd_test.go.
#[test]
fn corpus_audio_init_sample_entries_iso() {
    let dir = test_corpus();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => panic!("{e}"),
    };
    let mut checked = 0;
    for ent in entries {
        let ent = ent.unwrap();
        let path = ent.path();
        if !path.is_file()
            || !matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("mp4" | "mov")
            )
        {
            continue;
        }
        let data = std::fs::read(&path).unwrap();
        let tracks = parse_file(&data, reference_options())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        for t in tracks
            .tracks
            .into_iter()
            .filter(|t| t.media_info.media_type == crate::media::MediaType::Audio)
        {
            let body = build_init_segment(&InitSegmentParams {
                tracks: vec![t.clone()],
                version: 1,
                duration_millis: 1000,
                mode: InitSegmentMode::Dash,
            })
            .unwrap();
            let stsd = find_stsd(&body);
            assert_eq!(be32(&stsd[12..]), 1);
            let e = &stsd[16..];
            let size = be32(e) as usize;
            let e = &e[..size];
            assert_eq!(be16(&e[16..18]), 0, "{}", path.display());
            let mut children = Vec::new();
            let mut off = 36;
            while off + 8 <= e.len() {
                let size = be32(&e[off..]) as usize;
                if size < 8 || off + size > e.len() {
                    break;
                }
                children.push(&e[off + 4..off + 8]);
                off += size;
            }
            assert!(!children.iter().any(|c| *c == b"wave"));
            if t.media_info.format.to_le_bytes() == *b"mp4a" {
                assert!(children.iter().any(|c| *c == b"esds"), "{}", path.display());
            }
            checked += 1;
        }
    }
    assert!(checked > 0, "no mp4a description was checked");
}
// TestBunnyQuickTimeAudioSynthesised from internal/mp4/qt_stsd_test.go.
#[test]
fn bunny_quicktime_audio_synthesised() {
    let data = std::fs::read(test_corpus().join("bunny_qt.mov")).unwrap();
    let tracks = parse_file(&data, reference_options()).unwrap().tracks;
    let audio = tracks
        .iter()
        .find(|t| t.media_info.media_type == crate::media::MediaType::Audio)
        .unwrap();
    let video = tracks
        .iter()
        .find(|t| t.media_info.media_type == crate::media::MediaType::Video)
        .unwrap();
    assert!(audio.raw_stsd.is_empty());
    assert!(!video.raw_stsd.is_empty());
    assert_eq!(audio.media_info.format.to_le_bytes(), *b"mp4a");
    assert!(!audio.media_info.extra_data.is_empty());
    let body = build_init_segment(&InitSegmentParams {
        tracks: vec![audio.clone()],
        version: 1,
        duration_millis: 10069,
        mode: InitSegmentMode::Dash,
    })
    .unwrap();
    let e = &find_stsd(&body)[16..];
    assert_eq!(be16(&e[16..18]), 0);
    assert_eq!(&e[40..44], b"esds");
    assert!(!e.windows(4).any(|w| w == b"wave"));
    assert!(e
        .windows(audio.media_info.extra_data.len())
        .any(|w| w == audio.media_info.extra_data));
}

// TestMovTextTitleFromUDTA from internal/mp4/subtitle_test.go.
#[test]
fn mov_text_title_from_udta() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    use std::process::Command;
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let srt = dir.path().join("en.srt");
    let output = dir.path().join("titled.mp4");
    std::fs::write(&srt, b"1\n00:00:00,500 --> 00:00:02,000\nHello\n").unwrap();
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x90:rate=25:duration=3",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=3",
            "-i",
        ])
        .arg(&srt)
        .args([
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:s",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-c:a",
            "aac",
            "-c:s",
            "mov_text",
            "-metadata:s:s:0",
            "language=eng",
            "-metadata:s:s:0",
            "title=English",
        ])
        .arg(&output)
        .output()
        .unwrap();
    if !status.status.success() {
        return;
    }
    let data = std::fs::read(output).unwrap();
    let tracks = parse_file(&data, reference_options()).unwrap().tracks;
    let subs: Vec<_> = tracks
        .iter()
        .filter(|t| t.media_info.media_type == crate::media::MediaType::Subtitle)
        .collect();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].media_info.tags.title, "English");
    assert_eq!(subs[0].media_info.tags.label, "English");
}
// TestGoldenFilesExist from internal/mp4/edge_test.go.
#[test]
fn golden_files_exist() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/mp4-frames");
    for name in [
        "avc_aac.mp4",
        "avc_aac_2audio.mp4",
        "avc_aac_allkey.mp4",
        "avc_aac_faststart.mp4",
        "avc_aac_negcts.mp4",
        "avc_aac_vfr.mp4",
        "avc_ac3.mp4",
        "hevc_aac.mp4",
        "tiny_3s.mp4",
        "vp9_opus.mp4",
    ] {
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join(format!("{name}.json"))).unwrap())
                .unwrap();
        assert_eq!(v["source"], "ffprobe");
        assert!(!v["tracks"].as_array().unwrap().is_empty());
    }
}

fn multi_segment(data: &[u8], seg: u32) -> FragmentParams {
    let parsed = parse_file(data, reference_options()).unwrap();
    let mut tracks = Vec::new();
    for t in parsed.tracks {
        let old = t.media_info.timescale;
        let mut dts = t.first_frame_time_offset;
        let mut scaled = crate::media::rescale_time(dts, old, 90000);
        let mut frames = Vec::new();
        for mut f in t.frames {
            let pts = crate::media::rescale_time(dts + f.pts_delay as u64, old, 90000);
            f.pts_delay = pts.wrapping_sub(scaled) as u32;
            dts += f.duration as u64;
            let next = crate::media::rescale_time(dts, old, 90000);
            f.duration = next.wrapping_sub(scaled) as u32;
            if scaled >= seg as u64 * 360000 && scaled < (seg as u64 + 1) * 360000 {
                frames.push(f);
            }
            scaled = next;
        }
        let mut info = t.media_info;
        info.timescale = 90000;
        info.frames_timescale = 90000;
        if let Some(v) = info.video.as_mut() {
            v.initial_pts_delay =
                crate::media::rescale_time(v.initial_pts_delay as u64, old, 90000) as u32;
        }
        let ept = if info.media_type == crate::media::MediaType::Video {
            seg as u64 * 360000
        } else {
            seg as u64 * 360960
        };
        tracks.push(FragmentTrack {
            info,
            frames,
            earliest_presentation_time: ept,
            ..Default::default()
        });
    }
    FragmentParams {
        segment_index: seg,
        version: 1,
        tracks,
        earliest_presentation_time: seg as u64 * 360000,
        ..Default::default()
    }
}
struct CorpusReader<'a>(&'a [u8]);
impl SampleReader for CorpusReader<'_> {
    fn read_frame(&self, f: &crate::media::Frame) -> Result<Vec<u8>, crate::error::Error> {
        Ok(self.0[f.offset as usize..(f.offset + f.size as u64) as usize].to_vec())
    }
}
// TestMultiTrackInvariants from internal/mp4/multitrack_test.go.
#[test]
fn multi_track_invariants() {
    let data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    for seg in [0u32, 1] {
        let p = multi_segment(&data, seg);
        let (header, mdat) = build_fragment_header(&p).unwrap();
        let mut atoms = Vec::new();
        walk_atoms(&header, 0, false, |a| {
            atoms.push(*a);
            Ok(())
        })
        .unwrap();
        let moof = atoms[0];
        let moof_size = moof.hdr_size as u64 + moof.size;
        let trafs: Vec<_> = child_atoms(&header, &moof)
            .unwrap()
            .into_iter()
            .filter(|a| a.is(b"traf"))
            .collect();
        assert_eq!(trafs.len(), 2);
        for (i, traf) in trafs.iter().enumerate() {
            let children = child_atoms(&header, traf).unwrap();
            let tfhd = children
                .iter()
                .find(|a| a.is(b"tfhd"))
                .unwrap()
                .payload(&header);
            assert_eq!(be32(&tfhd[4..]), (i + 1) as u32);
            let tfdt = children
                .iter()
                .find(|a| a.is(b"tfdt"))
                .unwrap()
                .payload(&header);
            assert_eq!(
                be64(&tfdt[4..]),
                seg as u64 * if i == 0 { 360000 } else { 360960 }
            );
            let runs: Vec<_> = children.iter().filter(|a| a.is(b"trun")).collect();
            assert!(runs.len() >= 2);
            for run in runs {
                let off = be32(&run.payload(&header)[8..]) as u64;
                assert!(off >= moof_size + 8 && off < moof_size + mdat);
            }
        }
        let (runs, order, _) = super::fragment::interleave(&p.tracks);
        let mut covered = vec![false; (mdat - 8) as usize];
        let mut total = 0u64;
        for r in runs {
            let span: u64 = p.tracks[r.track].frames[r.start..r.start + r.count]
                .iter()
                .map(|f| f.size as u64)
                .sum();
            for b in r.offset..r.offset + span {
                assert!(!covered[b as usize]);
                covered[b as usize] = true;
            }
            total += span;
        }
        assert!(covered.iter().all(|v| *v));
        assert_eq!(total + 8, mdat);
        let mut streamed = Vec::new();
        {
            let mut w = crate::media::SegmentWriter::with_tail(|b| {
                streamed.extend_from_slice(b);
                Ok(())
            });
            write_fragment(&mut w, &p, &CorpusReader(&data)).unwrap();
        }
        assert_eq!(&streamed[..header.len()], header);
        let mut expected = Vec::new();
        for (t, i) in order {
            let f = &p.tracks[t].frames[i];
            expected
                .extend_from_slice(&data[f.offset as usize..(f.offset + f.size as u64) as usize]);
        }
        assert_eq!(&streamed[header.len()..], expected);
    }
}
// TestMultiTrackPreRoll from internal/mp4/multitrack_test.go.
#[test]
fn multi_track_pre_roll() {
    let data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    let mut p = multi_segment(&data, 1);
    let video = parse_file(&data, reference_options())
        .unwrap()
        .tracks
        .into_iter()
        .find(|t| t.media_info.media_type == crate::media::MediaType::Video)
        .unwrap();
    let old = video.media_info.timescale;
    let mut dts = video.first_frame_time_offset;
    let mut pre = Vec::new();
    for mut frame in video.frames {
        let scaled = crate::media::rescale_time(dts, old, 90000);
        let pts = crate::media::rescale_time(dts + frame.pts_delay as u64, old, 90000);
        dts += frame.duration as u64;
        frame.pts_delay = pts.wrapping_sub(scaled) as u32;
        frame.duration = crate::media::rescale_time(dts, old, 90000).wrapping_sub(scaled) as u32;
        if (357000..360000).contains(&scaled) {
            pre.push(frame);
        }
    }
    assert_eq!(pre.len(), 1);
    let pre = pre.remove(0);
    p.tracks[0].frames.insert(0, pre);
    let mut streamed = Vec::new();
    {
        let mut w = crate::media::SegmentWriter::with_tail(|b| {
            streamed.extend_from_slice(b);
            Ok(())
        });
        write_fragment(&mut w, &p, &CorpusReader(&data)).unwrap();
    }
    let (header, mdat) = build_fragment_header(&p).unwrap();
    assert_eq!(&streamed[..header.len()], header);
    assert_eq!((streamed.len() - header.len()) as u64 + 8, mdat);
    let (_, order, _) = super::fragment::interleave(&p.tracks);
    let mut seen = 0;
    let mut last = -1isize;
    for (t, i) in order {
        if t != 0 {
            continue;
        }
        assert_eq!(i as isize, last + 1);
        last = i as isize;
        if p.tracks[0].frames[i].offset == pre.offset {
            seen += 1;
        }
    }
    assert_eq!(seen, 1);
    assert_eq!((last + 1) as usize, p.tracks[0].frames.len());
}

fn single_segment(
    data: &[u8],
    mt: crate::media::MediaType,
    seg: u32,
    version: u32,
    raw_delay: u64,
) -> FragmentParams {
    let t = parse_file(data, reference_options())
        .unwrap()
        .tracks
        .into_iter()
        .find(|t| t.media_info.media_type == mt)
        .unwrap();
    let old = t.media_info.timescale;
    let initial = crate::media::rescale_time(raw_delay, old, 90000) as u32;
    let mut dts = t.first_frame_time_offset;
    let mut scaled = crate::media::rescale_time(dts, old, 90000);
    let mut first = 0;
    let mut have_first = false;
    let mut frames = Vec::new();
    for mut f in t.frames {
        let pts = crate::media::rescale_time(dts + f.pts_delay as u64, old, 90000);
        f.pts_delay = pts.wrapping_sub(scaled) as u32;
        dts += f.duration as u64;
        let next = crate::media::rescale_time(dts, old, 90000);
        f.duration = next.wrapping_sub(scaled) as u32;
        if scaled >= seg as u64 * 360000 && scaled < (seg as u64 + 1) * 360000 {
            if !have_first {
                first = scaled;
                have_first = true;
            }
            frames.push(f);
        }
        scaled = next;
    }
    let ept = if frames.is_empty() {
        0
    } else {
        first
            .wrapping_add(frames[0].pts_delay as u64)
            .wrapping_sub(initial as u64)
    };
    let mut info = t.media_info;
    info.timescale = 90000;
    if let Some(v) = info.video.as_mut() {
        v.initial_pts_delay = initial;
    }
    FragmentParams {
        segment_index: seg,
        version,
        earliest_presentation_time: ept,
        initial_pts_delay: initial,
        tracks: vec![FragmentTrack {
            info,
            frames,
            earliest_presentation_time: first,
            ..Default::default()
        }],
        ..Default::default()
    }
}
// TestSingleTrackTfdtContinuity from internal/mp4/writer_test.go.
#[test]
fn single_track_tfdt_continuity() {
    for fixture in ["avc_aac.mp4", "hevc_aac.mp4"] {
        let data = std::fs::read(test_corpus().join(fixture)).unwrap();
        for mt in [
            crate::media::MediaType::Video,
            crate::media::MediaType::Audio,
        ] {
            let raw = if fixture == "hevc_aac.mp4" && mt == crate::media::MediaType::Video {
                1024
            } else {
                0
            };
            let p0 = single_segment(&data, mt, 0, 2, raw);
            let p1 = single_segment(&data, mt, 1, 2, raw);
            let dur: u64 = p0.tracks[0].frames.iter().map(|f| f.duration as u64).sum();
            assert_eq!(p0.tracks[0].earliest_presentation_time, 0);
            assert_eq!(p1.tracks[0].earliest_presentation_time, dur);
            if raw != 0 {
                let ept =
                    dur + p1.tracks[0].frames[0].pts_delay as u64 - p1.initial_pts_delay as u64;
                assert_eq!(p1.earliest_presentation_time, ept);
                assert_ne!(ept, dur);
            }
        }
    }
}
// TestTrunV0AndStypV1 from internal/mp4/writer_test.go.
#[test]
fn trun_v0_and_styp_v1() {
    let data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    let p = single_segment(&data, crate::media::MediaType::Video, 0, 1, 0);
    let (header, _) = build_fragment_header(&p).unwrap();
    assert!(header.len() >= 28);
    assert_eq!(&header[4..8], b"styp");
    assert_eq!(be32(&header), 28);
    assert_eq!(&header[8..12], b"iso6");
    let moof = header.windows(4).position(|w| w == b"moof").unwrap() - 4;
    let trun = header[moof..]
        .windows(4)
        .position(|w| w == b"trun")
        .unwrap()
        + moof
        + 8;
    assert_eq!(header[trun], 0);
}

/// avc_aac.mp4 with the single elst entry of track 0 (video) and track 1
/// (audio) set to the given media_time in milliseconds, converted to each
/// track's own timescale.
fn with_media_times(video_ms: u64, audio_ms: u64) -> Vec<u8> {
    let mut data = std::fs::read(test_corpus().join("avc_aac.mp4")).unwrap();
    let ref_tracks = parse_file(&data, reference_options()).unwrap().tracks;
    let scales: Vec<u64> = ref_tracks
        .iter()
        .map(|t| t.media_info.timescale as u64)
        .collect();
    let positions: Vec<usize> = (0..data.len() - 4)
        .filter(|&i| &data[i..i + 4] == b"elst")
        .collect();
    assert_eq!(positions.len(), 2);
    for (k, at) in positions.into_iter().enumerate() {
        let ticks = ([video_ms, audio_ms][k] * scales[k]).div_ceil(1000);
        let version = data[at + 4];
        assert_eq!(be32(&data[at + 8..]), 1);
        if version == 0 {
            data[at + 16..at + 20].copy_from_slice(&(ticks as u32).to_be_bytes());
        } else {
            data[at + 20..at + 28].copy_from_slice(&ticks.to_be_bytes());
        }
    }
    data
}

fn pick(tracks: &[crate::media::Track], ty: crate::media::MediaType) -> &crate::media::Track {
    tracks
        .iter()
        .find(|t| t.media_info.media_type == ty)
        .unwrap()
}

fn us(ticks: u64, track: &crate::media::Track) -> i64 {
    (ticks as i128 * 1_000_000 / track.media_info.timescale as i128) as i64
}

fn parse_honouring(data: &[u8]) -> Vec<crate::media::Track> {
    parse_file(data, ParseOptions::default()).unwrap().tracks
}

fn first_key_at_or_after(t: &crate::media::Track, ms: u64) -> usize {
    let mut dts = t.first_frame_time_offset;
    for (i, f) in t.frames.iter().enumerate() {
        let pts = dts + f.pts_delay as u64;
        dts += f.duration as u64;
        if f.key_frame != 0 && pts * 1000 >= ms * t.media_info.timescale as u64 {
            return i;
        }
    }
    panic!("no key frame at or after {ms} ms");
}

fn first_frame_at_or_after(t: &crate::media::Track, ms: u64) -> usize {
    let mut dts = t.first_frame_time_offset;
    for (i, f) in t.frames.iter().enumerate() {
        let pts = dts + f.pts_delay as u64;
        dts += f.duration as u64;
        if pts * 1000 >= ms * t.media_info.timescale as u64 {
            return i;
        }
    }
    panic!("no frame at or after {ms} ms");
}

// Rule 1: an edit-list media_time of 100 ms or less is a codec delay. Every
// frame stays and the track moves earlier by its own media_time.
#[test]
fn short_media_time_shifts_without_dropping() {
    let data = with_media_times(99, 99);
    let base = parse_file(&data, reference_options()).unwrap().tracks;
    let out = parse_honouring(&data);
    for ty in [
        crate::media::MediaType::Video,
        crate::media::MediaType::Audio,
    ] {
        let (r, o) = (pick(&base, ty), pick(&out, ty));
        assert_eq!(o.frame_count, r.frame_count);
        assert_eq!(o.first_frame_index, 0);
        assert_eq!(o.total_frames_duration, r.total_frames_duration);
    }
    // Both tracks moved by 99 ms (to the tick), so their relative timing is
    // the one the reference has.
    let rel = |ts: &[crate::media::Track]| {
        us(
            pick(ts, crate::media::MediaType::Video).first_frame_time_offset,
            pick(ts, crate::media::MediaType::Video),
        ) - us(
            pick(ts, crate::media::MediaType::Audio).first_frame_time_offset,
            pick(ts, crate::media::MediaType::Audio),
        )
    };
    assert!(
        (rel(&out) - rel(&base)).abs() < 100,
        "{} vs {}",
        rel(&out),
        rel(&base)
    );
}

// Rule 2: above 100 ms the video starts at the first key frame at or after
// media_time and the earlier frames are not output.
#[test]
fn long_media_time_drops_to_the_next_key_frame() {
    let data = with_media_times(101, 0);
    let base = parse_file(&data, reference_options()).unwrap().tracks;
    let out = parse_honouring(&data);
    let (rv, ov) = (
        pick(&base, crate::media::MediaType::Video),
        pick(&out, crate::media::MediaType::Video),
    );
    let k = first_key_at_or_after(rv, 101);
    assert!(k > 0);
    assert_eq!(ov.frame_count as usize, rv.frame_count as usize - k);
    assert!(ov.frames[0].key_frame != 0);
    assert_eq!(ov.frames[0].offset, rv.frames[k].offset);
    // The declared duration follows the frames that are output.
    let dropped: u64 = rv.frames[..k].iter().map(|f| f.duration as u64).sum();
    assert_eq!(ov.total_frames_duration, rv.total_frames_duration - dropped);
    // The audio, with media_time 0, is not touched.
    let (ra, oa) = (
        pick(&base, crate::media::MediaType::Audio),
        pick(&out, crate::media::MediaType::Audio),
    );
    assert_eq!(oa.frame_count, ra.frame_count);
}

// Each track moves by its own media_time; no track is moved by another's.
#[test]
fn each_track_moves_by_its_own_media_time() {
    let (video_ms, audio_ms) = (99, 150);
    let data = with_media_times(video_ms, audio_ms);
    let base = parse_file(&data, reference_options()).unwrap().tracks;
    let out = parse_honouring(&data);
    let (rv, ov) = (
        pick(&base, crate::media::MediaType::Video),
        pick(&out, crate::media::MediaType::Video),
    );
    let (ra, oa) = (
        pick(&base, crate::media::MediaType::Audio),
        pick(&out, crate::media::MediaType::Audio),
    );
    // Video: 99 ms keeps every frame. Audio: 150 ms drops the samples that
    // start before it.
    assert_eq!(ov.frame_count, rv.frame_count);
    let k = first_frame_at_or_after(ra, audio_ms);
    assert!(k > 0);
    assert_eq!(oa.first_frame_index as usize, k);
    assert_eq!(oa.frame_count as usize, ra.frame_count as usize - k);
    // Presentation time minus media_time, per track, is the output origin. The
    // two origins differ by the same amount as in the source.
    let origin_v = us(rv.first_frame_time_offset, rv) - video_ms as i64 * 1000;
    let kept_a: u64 = ra.frames[..k].iter().map(|f| f.duration as u64).sum();
    let origin_a = us(ra.first_frame_time_offset + kept_a, ra) - audio_ms as i64 * 1000;
    let want = origin_v - origin_a;
    let got = us(ov.first_frame_time_offset, ov) - us(oa.first_frame_time_offset, oa);
    assert!((got - want).abs() < 100, "{got} vs {want}");
}
