use super::reader::*;
use super::*;
use crate::media;
fn elem(id: u32, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() < 127);
    let bytes = id.to_be_bytes();
    let at = bytes.iter().position(|v| *v != 0).unwrap_or(3);
    let mut out = bytes[at..].to_vec();
    out.push(0x80 | payload.len() as u8);
    out.extend_from_slice(payload);
    out
}
fn uint(v: u64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let p = b.iter().position(|x| *x != 0).unwrap_or(7);
    b[p..].to_vec()
}
fn video(default: Option<u64>, name: Option<&str>, forced: u64, transfer: u64) -> Vec<u8> {
    video_at(default, name, forced, transfer, 33333333)
}
fn video_at(
    default: Option<u64>,
    name: Option<&str>,
    forced: u64,
    transfer: u64,
    default_duration: u64,
) -> Vec<u8> {
    let mut v = elem(ID_VIDEO_PIXEL_WIDTH, &uint(640));
    v.extend(elem(ID_VIDEO_PIXEL_HEIGHT, &uint(360)));
    v.extend(elem(
        ID_VIDEO_COLOUR,
        &elem(ID_VIDEO_TRANSFER_CHARACTERISTICS, &uint(transfer)),
    ));
    let mut fields = elem(ID_TRACK_NUMBER, &uint(1));
    for (id, bytes) in [
        (ID_TRACK_TYPE, uint(1)),
        (ID_TRACK_CODEC_ID, b"V_MPEG4/ISO/AVC".to_vec()),
        (ID_TRACK_CODEC_PRIVATE, vec![1]),
        (ID_TRACK_DEFAULT_DURATION, uint(default_duration)),
        (ID_TRACK_LANGUAGE, b"und".to_vec()),
        (ID_TRACK_FLAG_FORCED, uint(forced)),
        (ID_TRACK_VIDEO, v),
    ] {
        fields.extend(elem(id, &bytes));
    }
    if let Some(d) = default {
        fields.extend(elem(ID_TRACK_FLAG_DEFAULT, &uint(d)));
    }
    if let Some(n) = name {
        fields.extend(elem(ID_TRACK_NAME, n.as_bytes()));
    }
    elem(ID_TRACK_ENTRY, &fields)
}
fn params() -> media::ParseParams {
    media::ParseParams {
        codecs_mask: u64::MAX,
        ..Default::default()
    }
}
// TestMKVProbeFields and TestMKVFlagDefaultAbsentIsTrue.
#[test]
fn probe_fields_and_default_flag() {
    let raw = parse_tracks(&video(Some(1), Some("Main"), 1, 16)).unwrap();
    assert_eq!(raw.len(), 1);
    assert!(raw[0].default_flag);
    assert!(raw[0].forced_flag);
    assert!(raw[0].name_set);
    assert_eq!(raw[0].name, b"Main");
    assert_eq!(raw[0].transfer_char, 16);
    let tracks = build_tracks(&raw, 1000, 12021, &params(), &SourceTags::default()).unwrap();
    assert_eq!(tracks.len(), 1);
    let t = &tracks[0];
    assert!(t.media_info.tags.is_default);
    assert_eq!(t.media_info.tags.title, "Main");
    assert_eq!(t.media_info.tags.label, "Main");
    assert!(t.forced);
    assert_eq!(t.media_info.video.as_ref().unwrap().colour_transfer, 16);
    let raw = parse_tracks(&video(None, None, 0, 1)).unwrap();
    assert!(raw[0].default_flag);
    assert!(!raw[0].name_set);
    let raw = parse_tracks(&video(Some(0), None, 0, 1)).unwrap();
    assert!(!raw[0].default_flag);
    let tracks = build_tracks(&raw, 1000, 12021, &params(), &SourceTags::default()).unwrap();
    assert!(!tracks[0].media_info.tags.is_default);
    assert_eq!(tracks[0].media_info.tags.title, "");
    assert_eq!(tracks[0].media_info.tags.label, "und");
}
// TestMKVSubtitleDefaultLanguage from language_default_test.go.
#[test]
fn subtitle_default_language() {
    let mk = |lang: Vec<u8>| {
        let mut fields = elem(ID_TRACK_NUMBER, &uint(2));
        fields.extend(elem(ID_TRACK_TYPE, &uint(0x11)));
        fields.extend(elem(ID_TRACK_CODEC_ID, b"S_TEXT/ASS"));
        fields.extend(lang);
        elem(ID_TRACK_ENTRY, &fields)
    };
    let raw = parse_tracks(&mk(elem(0x22b59d, b"en-US"))).unwrap();
    assert_eq!(raw[0].language, b"eng");
    let tracks = build_tracks(&raw, 1000, 12021, &params(), &SourceTags::default()).unwrap();
    assert_eq!(tracks.len(), 1);
    let tags = &tracks[0].media_info.tags;
    assert_eq!(tags.lang_str, "eng");
    assert_ne!(tags.language, 0);
    assert_eq!(tags.label, "English");
    let raw = parse_tracks(&mk(elem(ID_TRACK_LANGUAGE, b"und"))).unwrap();
    let tracks = build_tracks(&raw, 1000, 12021, &params(), &SourceTags::default()).unwrap();
    assert_eq!(tracks[0].media_info.tags.lang_str, "und");
    assert_eq!(tracks[0].media_info.tags.label, "und");
}

// Duration, track-count, frame-count, GOP-size and EBML error-class limits.
#[test]
fn duration_and_track_count_limits() {
    let mut parts = vec![Vec::new(); SECTION_COUNT];
    let mut info = elem(ID_TIMECODE_SCALE, &uint(1_000_000));
    let limit = (media::MAX_DURATION_SEC as u64 * 1000) as f64;
    info.extend(elem(ID_DURATION, &limit.to_be_bytes()));
    parts[SECTION_INFO] = info.clone();
    parts[SECTION_LAYOUT] = vec![0; 16];
    assert!(parse_metadata(&params(), &parts, &SourceTags::default())
        .unwrap()
        .tracks
        .is_empty());
    parts[SECTION_INFO] = elem(ID_TIMECODE_SCALE, &uint(1_000_000));
    parts[SECTION_INFO].extend(elem(ID_DURATION, &(limit + 1.0).to_be_bytes()));
    assert!(parse_metadata(&params(), &parts, &SourceTags::default())
        .unwrap_err()
        .is(&ERR_BAD_DATA));
    let mk = |n| {
        (0..n)
            .map(|i| RawTrack {
                num: i + 1,
                typ: 1,
                codec_id: b"V_MPEG4/ISO/AVC".to_vec(),
                codec_private: vec![1, 0x64, 0],
                pixel_width: 320,
                pixel_height: 240,
                default_duration: 33333333,
                ..Default::default()
            })
            .collect::<Vec<_>>()
    };
    for n in [64, 65] {
        assert_eq!(
            build_tracks(&mk(n), 1000, 12000, &params(), &SourceTags::default())
                .unwrap()
                .len(),
            n as usize
        );
    }
    assert!(
        build_tracks(&mk(66), 1000, 12000, &params(), &SourceTags::default())
            .unwrap_err()
            .is(&ERR_BAD_REQUEST)
    );
    assert!(!media::track_count_exceeded(64));
    assert!(media::track_count_exceeded(65));
}
fn corpus(name: &str) -> Vec<u8> {
    let root = std::env::var_os("VOD_TEST_CORPUS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/files")
        });
    std::fs::read(root.join(name)).unwrap()
}
#[test]
fn frame_count_and_error_limits() {
    let data = corpus("avc_aac.mkv");
    let mut p = params();
    p.max_frame_count = 8;
    assert!(parse_all(&data, &p).unwrap_err().is(&ERR_BAD_DATA));
    let tracks = parse_all(&data, &params()).unwrap();
    assert!(tracks.iter().map(|t| t.frame_count).sum::<u32>() < media::DEFAULT_MAX_FRAME_COUNT);
    for cut in [40, 52, 100, 754, 1000, data.len() - 100] {
        if let Err(e) = parse_all(&data[..cut], &params()) {
            assert!(
                e.is(&ERR_BAD_DATA) || e.is(&ERR_BAD_REQUEST) || e.is(&crate::ebml::ERR_BAD_DATA),
                "cut {cut}: {e}"
            );
        }
    }
}
#[test]
fn gop_size_limit() {
    use super::frames::{FrameParser, TrackParseCtx};
    let mut parser = FrameParser {
        buf_base: 0,
        contexts: vec![TrackParseCtx {
            track_number: 1,
            ..Default::default()
        }],
        av: vec![0],
        subs: Default::default(),
        timescale: 1000,
        state: 0,
        start_time: 0,
        end_time: 0,
        frames_left: 0,
        max_time: u32::MAX as u64,
        cluster_tcs: vec![],
        cluster_start: 0,
        pinned_min: None,
        raw: false,
        starts_late: false,
        end_lead: None,
    };
    let block = [0x81, 0, 0, 0];
    for _ in 0..601 {
        parser.parse_block(&block, 0, 0, 0, 0).unwrap();
    }
    assert!(parser
        .parse_block(&block, 0, 0, 0, 0)
        .unwrap_err()
        .is(&ERR_BAD_DATA));
    assert!(!media::gop_size_exceeded(600));
    assert!(media::gop_size_exceeded(601));
}

// TestSubtitleCodecMapping: all text and image codecs and type contradiction.
#[test]
fn subtitle_codec_mapping() {
    use media::{CodecId as C, MediaType as M};
    let mut raw = vec![
        RawTrack {
            num: 1,
            typ: 1,
            codec_id: b"V_MPEG4/ISO/AVC".to_vec(),
            codec_private: vec![1, 2, 3, 4, 5],
            default_flag: true,
            default_duration: 40000000,
            pixel_width: 320,
            pixel_height: 180,
            ..Default::default()
        },
        RawTrack {
            num: 2,
            typ: 2,
            codec_id: b"A_AAC".to_vec(),
            codec_private: vec![0x12, 0x10],
            default_flag: true,
            sample_rate: 48000.0,
            channels: 2,
            ..Default::default()
        },
    ];
    let ids: [&[u8]; 7] = [
        b"S_TEXT/UTF8",
        b"S_TEXT/ASS",
        b"S_TEXT/SSA",
        b"S_TEXT/WEBVTT",
        b"S_HDMV/PGS",
        b"S_VOBSUB",
        b"S_DVBSUB",
    ];
    for (i, id) in ids.iter().enumerate() {
        raw.push(RawTrack {
            num: i as u64 + 3,
            typ: 0x11,
            codec_id: id.to_vec(),
            default_flag: true,
            forced_flag: i == 1,
            language: match i {
                0 => b"eng".to_vec(),
                1 => b"jpn".to_vec(),
                _ => vec![],
            },
            name: if i == 1 { b"Signs".to_vec() } else { vec![] },
            name_set: i == 1,
            ..Default::default()
        });
    }
    raw.push(RawTrack {
        num: 10,
        typ: 1,
        codec_id: b"S_TEXT/UTF8".to_vec(),
        ..Default::default()
    });
    let tracks = build_tracks(&raw, 1000, 12000, &params(), &SourceTags::default()).unwrap();
    let subs: Vec<_> = tracks
        .iter()
        .filter(|t| t.media_info.media_type == M::Subtitle)
        .collect();
    let codecs = [
        C::SRT,
        C::ASS,
        C::SSA,
        C::WebVTT,
        C::PGS,
        C::VobSub,
        C::DVBSub,
    ];
    assert_eq!(subs.len(), codecs.len());
    for (i, t) in subs.iter().enumerate() {
        let info = &t.media_info;
        assert_eq!(info.codec_id, codecs[i]);
        assert_eq!(
            info.tags.lang_str,
            match i {
                0 => "eng",
                1 => "jpn",
                _ => "",
            }
        );
        assert_eq!(info.tags.title, if i == 1 { "Signs" } else { "" });
        assert_eq!(t.forced, i == 1);
        assert!(info.tags.is_default);
        assert_eq!(t.index, i as u32);
        assert_eq!(info.format, 0);
        assert!(info.video.is_none() && info.audio.is_none());
    }
}

/// A TrackEntry of `typ` and `codec` with `encodings` as its ContentEncodings.
fn encoded_track(number: u64, typ: u64, codec: &str, encodings: &[Vec<u8>]) -> Vec<u8> {
    let mut fields = elem(ID_TRACK_NUMBER, &uint(number));
    fields.extend(elem(ID_TRACK_TYPE, &uint(typ)));
    fields.extend(elem(ID_TRACK_CODEC_ID, codec.as_bytes()));
    fields.extend(elem(ID_TRACK_CODEC_PRIVATE, &[0x11, 0x90]));
    fields.extend(elem(ID_TRACK_DEFAULT_DURATION, &uint(33333333)));
    if !encodings.is_empty() {
        let list: Vec<u8> = encodings
            .iter()
            .flat_map(|e| elem(ID_CONTENT_ENCODING, e))
            .collect();
        fields.extend(elem(ID_CONTENT_ENCODINGS, &list));
    }
    elem(ID_TRACK_ENTRY, &fields)
}
fn build(entries: &[Vec<u8>]) -> Result<Vec<media::Track>, crate::error::Error> {
    let raw = parse_tracks(&entries.concat())?;
    build_tracks(&raw, 1000, 12000, &params(), &SourceTags::default())
}
const AVC: &str = "V_MPEG4/ISO/AVC";
/// ContentEncodingType 1 with AES.
fn encryption() -> Vec<u8> {
    let mut e = elem(ID_CONTENT_ENCODING_TYPE, &uint(1));
    e.extend(elem(ID_CONTENT_ENCRYPTION, &elem(0x47E1, &uint(5))));
    e
}
/// Header stripping, with ContentEncodingType written or left at its default.
fn compression(explicit_type: bool) -> Vec<u8> {
    let mut e = Vec::new();
    if explicit_type {
        e.extend(elem(ID_CONTENT_ENCODING_TYPE, &uint(0)));
    }
    let mut settings = elem(0x4254, &uint(3));
    settings.extend(elem(0x4255, &[0]));
    e.extend(elem(0x5034, &settings));
    e
}
#[test]
fn encrypted_video_or_audio_refuses_the_file() {
    let type_only = elem(ID_CONTENT_ENCODING_TYPE, &uint(1));
    let no_type = elem(ID_CONTENT_ENCRYPTION, &elem(0x47E1, &uint(5)));
    for encodings in [
        vec![encryption()],
        vec![type_only],
        vec![no_type],
        vec![compression(true), encryption()],
        vec![encryption(), compression(true)],
        vec![encryption(), compression(false)],
    ] {
        let clear_audio = encoded_track(2, 2, "A_AAC", &[]);
        let video = encoded_track(1, 1, AVC, &encodings);
        assert!(build(&[video, clear_audio])
            .unwrap_err()
            .is(&media::ERR_PROTECTED));
        let clear_video = encoded_track(1, 1, AVC, &[]);
        let audio = encoded_track(2, 2, "A_AAC", &encodings);
        assert!(build(&[clear_video, audio])
            .unwrap_err()
            .is(&media::ERR_PROTECTED));
    }
}
#[test]
fn encrypted_subtitle_is_left_out_alone() {
    let tracks = build(&[
        encoded_track(1, 1, AVC, &[]),
        encoded_track(2, 0x11, "S_TEXT/UTF8", &[encryption()]),
        encoded_track(3, 0x11, "S_TEXT/UTF8", &[]),
    ])
    .unwrap();
    let got: Vec<_> = tracks
        .iter()
        .map(|t| (t.media_info.track_id, t.index, t.container_index))
        .collect();
    assert_eq!(got, [(1, 0, 0), (3, 0, 2)]);
}
#[test]
fn compressed_tracks_are_not_protected() {
    let empty = Vec::new();
    for encoding in [compression(true), compression(false), empty] {
        let tracks = build(&[
            encoded_track(1, 1, AVC, std::slice::from_ref(&encoding)),
            encoded_track(2, 2, "A_AAC", std::slice::from_ref(&encoding)),
            encoded_track(3, 0x11, "S_TEXT/UTF8", std::slice::from_ref(&encoding)),
        ])
        .unwrap();
        assert_eq!(tracks.len(), 3);
    }
}
#[test]
fn malformed_content_encodings_are_a_parse_error() {
    let overlong_type = elem(ID_CONTENT_ENCODING_TYPE, &[0; 9]);
    let child_past_its_parent = vec![0x50, 0x33, 0x84, 1];
    let huge_size = vec![0x50, 0x35, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe];
    let cut_id = vec![0x50];
    for bad in [overlong_type, child_past_its_parent, huge_size, cut_id] {
        let err = build(&[encoded_track(1, 1, AVC, std::slice::from_ref(&bad))]).unwrap_err();
        assert!(err.is(&crate::ebml::ERR_BAD_DATA), "{bad:x?}: {err}");
    }
}

/// A ContentEncoding of the frames with ContentCompAlgo `algo`.
fn compression_algo(algo: u64) -> Vec<u8> {
    elem(
        ID_CONTENT_COMPRESSION,
        &elem(ID_CONTENT_COMP_ALGO, &uint(algo)),
    )
}
#[test]
fn unsupported_compression_is_refused() {
    const BZLIB: u64 = 1;
    const LZO: u64 = 2;
    let unknown_type = elem(ID_CONTENT_ENCODING_TYPE, &uint(2));
    for encodings in [
        vec![compression_algo(BZLIB)],
        vec![compression_algo(LZO)],
        vec![compression_algo(4)],
        vec![unknown_type],
        vec![compression(true), compression(true)],
    ] {
        for refused in [
            encoded_track(1, 1, AVC, &encodings),
            encoded_track(1, 2, "A_AAC", &encodings),
        ] {
            let err = build(&[refused]).unwrap_err();
            assert!(err.is(&media::ERR_UNSUPPORTED_COMPRESSION), "{err}");
        }
        // A subtitle track, or a track vod does not serve, does not stop the file.
        let tracks = build(&[
            encoded_track(1, 1, AVC, &[]),
            encoded_track(2, 2, "A_UNKNOWN", &encodings),
            encoded_track(3, 0x11, "S_TEXT/UTF8", &encodings),
            encoded_track(4, 0x11, "S_TEXT/UTF8", &[]),
        ])
        .unwrap();
        let got: Vec<_> = tracks
            .iter()
            .map(|t| (t.media_info.track_id, t.index))
            .collect();
        assert_eq!(got, [(1, 0), (4, 0)]);
    }
}
#[test]
fn packing_follows_the_content_encoding() {
    use media::Packing;
    let private = [0x11, 0x90];
    let packed = |scope: u64, stored: &[u8], algo: &[u8]| {
        let encoding = [
            elem(ID_CONTENT_ENCODING_SCOPE, &uint(scope)),
            elem(ID_CONTENT_COMPRESSION, algo),
        ];
        let mut fields = elem(ID_TRACK_NUMBER, &uint(1));
        fields.extend(elem(ID_TRACK_TYPE, &uint(2)));
        fields.extend(elem(ID_TRACK_CODEC_ID, b"A_AAC"));
        // The encodings can come before what they apply to.
        fields.extend(elem(
            ID_CONTENT_ENCODINGS,
            &elem(ID_CONTENT_ENCODING, &encoding.concat()),
        ));
        fields.extend(elem(ID_TRACK_CODEC_PRIVATE, stored));
        let tracks = build(&[elem(ID_TRACK_ENTRY, &fields)]).unwrap();
        let info = tracks.into_iter().next().map(|t| t.media_info);
        info.map(|i| (i.packing, i.extra_data, i.audio.unwrap().channels))
    };
    let zlib = crate::mkv::repack::zlib(&private);
    let strip = [
        elem(ID_CONTENT_COMP_ALGO, &uint(3)),
        elem(ID_CONTENT_COMP_SETTINGS, &private[..1]),
    ]
    .concat();
    let no_settings = elem(ID_CONTENT_COMP_ALGO, &uint(3));
    let stripped = Packing::Strip(private[..1].to_vec());
    for (scope, stored, algo, want) in [
        (1, &private[..], &[][..], Packing::Zlib),
        (2, &zlib, &[], Packing::None),
        (3, &zlib, &[], Packing::Zlib),
        (1, &private, &strip, stripped.clone()),
        (3, &private[1..], &strip, stripped),
        (3, &private, &no_settings, Packing::None),
    ] {
        let got = packed(scope, stored, algo);
        assert_eq!(got, Some((want, private.to_vec(), 2)), "scope {scope}");
    }
    // A CodecPrivate that does not inflate is absent, and AAC needs one.
    assert_eq!(packed(2, &private, &[]), None);
    // An absent one is not the stripped prefix.
    assert_eq!(packed(3, &[], &strip), None);

    // Without ContentEncodingScope, or anything else: zlib frames.
    let tracks = build(&[encoded_track(1, 2, "A_AAC", &[Vec::new()])]).unwrap();
    assert_eq!(tracks[0].media_info.packing, Packing::Zlib);
    let tracks = build(&[encoded_track(1, 2, "A_AAC", &[])]).unwrap();
    assert_eq!(tracks[0].media_info.packing, Packing::None);
}

/// V-S2: a 23.976 fps Matroska track declares DefaultDuration 41708333 ns. Its
/// 1 ms timescale rounds that to 42 ticks, and FRAME-RATE taken from the
/// ticks said 23.809 (the reference says the same). ffprobe and the
/// declaration say 24000/1001, so the rate comes from the nanoseconds.
#[test]
fn frame_rate_comes_from_the_declared_nanosecond_duration() {
    for (ns, ticks, want) in [
        (41_708_333u64, 42u32, "23.976"),
        (33_333_333, 33, "30.000"),
        (40_000_000, 40, "25.000"),
        (16_683_333, 17, "59.940"),
    ] {
        let entry = video_at(None, None, 0, 1, ns);
        let raw = parse_tracks(&entry).unwrap();
        let tracks = build_tracks(&raw, 1000, 12021, &params(), &SourceTags::default()).unwrap();
        let info = &tracks[0].media_info;
        assert_eq!(
            (info.min_frame_duration, info.frame_duration_ns),
            (ticks, ns)
        );
        let milli = media::frame_rate_milli(
            info.timescale,
            info.min_frame_duration,
            info.frame_duration_ns,
        );
        assert_eq!(
            format!("{}.{:03}", milli / 1000, milli % 1000),
            want,
            "{ns} ns"
        );
        let track = crate::hls::track_from_media_info(info, 0, "avc1.42c01e", false);
        assert_eq!(track.frame_duration_ns, ns);
    }
}
