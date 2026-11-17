use super::*;
use crate::segment::{SegmentDurationItem, SegmentDurations};
fn track(media_type: MediaType) -> Track {
    Track {
        media_type,
        ..Default::default()
    }
}
fn durations(items: &[(u32, u32, u64, bool)]) -> SegmentDurations {
    SegmentDurations {
        timescale: 1000,
        items: items
            .iter()
            .map(
                |&(segment_index, repeat_count, duration, discontinuity)| SegmentDurationItem {
                    segment_index,
                    repeat_count,
                    duration,
                    discontinuity,
                    ..Default::default()
                },
            )
            .collect(),
        ..Default::default()
    }
}
fn build(set: &PlaylistSet, durations: &SegmentDurations, container: ContainerFormat) -> String {
    String::from_utf8(
        build_index_playlist(&IndexParams {
            conf: &Config::default(),
            base_url: "",
            segments_base_url: "",
            container,
            set,
            durations,
            max_segment_duration: 4000,
            encryption: EncryptionMethod::None,
        })
        .unwrap(),
    )
    .unwrap()
}
#[test]
fn format_double_cases() {
    for (n, s, want) in [
        (4000, 1000, "4.000"),
        (21, 1000, "0.021"),
        (3021, 1000, "3.021"),
        (0, 1000, "0.000"),
        (4, 1, "4"),
        (0, 1, "0"),
        (4500, 1000, "4.500"),
    ] {
        assert_eq!(format_double(n, s), want);
    }
}
#[test]
fn tracks_spec_cases() {
    let v = track(MediaType::Video);
    let a = track(MediaType::Audio);
    let sub = track(MediaType::Subtitle);
    for (tracks, want) in [
        (vec![Some(&v), Some(&a)], "-v1-a1"),
        (vec![Some(&a)], "-a1"),
        (vec![Some(&v)], "-v1"),
        (vec![Some(&v), Some(&a), Some(&sub)], "-v1-a1"),
        (vec![Some(&sub)], ""),
        (vec![None, Some(&a)], "-a1"),
    ] {
        assert_eq!(tracks_spec(&tracks, false), want);
    }
    let v2 = Track {
        index: 1,
        ..v.clone()
    };
    let a2 = Track {
        index: 2,
        ..a.clone()
    };
    assert_eq!(tracks_spec(&[Some(&v2), Some(&a2)], false), "-v2-a3");
    let v2 = Track {
        sequence_index: 1,
        ..v.clone()
    };
    assert_eq!(tracks_spec(&[Some(&v), Some(&v2)], true), "-f1-v1-f2-v1");
    let v2 = Track {
        sequence_id: "abc".into(),
        ..v.clone()
    };
    assert_eq!(tracks_spec(&[Some(&v2)], true), "-sabc-v1");
    let v2 = Track {
        sequence_id: "0123456789abcdef".into(),
        ..v
    };
    assert_eq!(tracks_spec(&[Some(&v2)], true), "-f1-v1");
}
#[test]
fn index_url_cases() {
    let mut v = track(MediaType::Video);
    let mut a = track(MediaType::Audio);
    assert_eq!(
        index_url("index", &[Some(&v), Some(&a)], false, "", ""),
        "index-v1-a1.m3u8"
    );
    assert_eq!(
        index_url("index", &[Some(&v), Some(&a)], false, "http://h/local/", ""),
        "http://h/local/index-v1-a1.m3u8"
    );
    v.file_uri = "f.mp4".into();
    a.file_uri = "f.mp4".into();
    assert_eq!(
        index_url("index", &[Some(&v), Some(&a)], false, "http://h", "set-uri"),
        "http://hf.mp4/index-v1-a1.m3u8"
    );
    a.file_uri = "other.mp4".into();
    assert_eq!(
        index_url("index", &[Some(&v), Some(&a)], false, "http://h", "set-uri"),
        "http://hset-uri/index-v1-a1.m3u8"
    );
}
#[test]
fn index_playlist_cases() {
    let mut set = PlaylistSet {
        tracks: vec![Some(track(MediaType::Video)), Some(track(MediaType::Audio))],
        media_type_vod: true,
        presentation_end: true,
        ..Default::default()
    };
    let ds = durations(&[(0, 3, 4000, false), (3, 1, 21, false)]);
    assert_eq!(build(&set,&ds,ContainerFormat::MpegTs),"#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-ALLOW-CACHE:YES\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-VERSION:3\n#EXT-X-MEDIA-SEQUENCE:1\n#EXTINF:4.000,\nseg-1-v1-a1.ts\n#EXTINF:4.000,\nseg-2-v1-a1.ts\n#EXTINF:4.000,\nseg-3-v1-a1.ts\n#EXTINF:0.021,\nseg-4-v1-a1.ts\n#EXT-X-ENDLIST\n");
    assert!(build(
        &set,
        &durations(&[(0, 1, 3021, false)]),
        ContainerFormat::MpegTs
    )
    .contains("#EXT-X-TARGETDURATION:4\n"));
    assert!(build(
        &set,
        &durations(&[(0, 1, 4500, false)]),
        ContainerFormat::MpegTs
    )
    .contains("#EXT-X-TARGETDURATION:5\n#EXT-X-ALLOW-CACHE:YES\n"));
    let f = build(&set, &ds, ContainerFormat::Fmp4);
    for s in [
        "#EXT-X-VERSION:6\n",
        "#EXT-X-MAP:URI=\"init-v1-a1.mp4\"\n",
        "seg-1-v1-a1.m4s\n",
    ] {
        assert!(f.contains(s));
    }
    set.use_discontinuity = true;
    set.has_initial_clip = true;
    let f = build(
        &set,
        &durations(&[(0, 1, 4000, false), (1, 1, 4000, true)]),
        ContainerFormat::Fmp4,
    );
    assert!(f.contains("#EXT-X-MAP:URI=\"init-c1-v1-a1.mp4\"\n"));
    assert!(f.contains("#EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"init-c2-v1-a1.mp4\"\n"));
    let f = build(
        &set,
        &durations(&[(0, 1, 4000, false), (1, 1, 0, true)]),
        ContainerFormat::MpegTs,
    );
    assert!(!f.contains("seg-2-"));
    let f = build(
        &set,
        &durations(&[(4, 1, 4000, false)]),
        ContainerFormat::MpegTs,
    );
    assert!(f.contains("#EXT-X-MEDIA-SEQUENCE:5\n"));
    assert!(f.contains("seg-5-v1-a1.ts\n"));
    set.media_type_vod = false;
    set.presentation_end = false;
    let f = build(&set, &ds, ContainerFormat::MpegTs);
    assert!(!f.contains("ENDLIST") && !f.contains("PLAYLIST-TYPE"));
    set.is_live_event = true;
    assert!(build(&set, &ds, ContainerFormat::MpegTs).contains("#EXT-X-PLAYLIST-TYPE:EVENT\n"));
    set.tracks = vec![Some(track(MediaType::Subtitle))];
    let f = build(&set, &ds, ContainerFormat::Fmp4);
    assert!(
        f.contains("seg-1.vtt\n") && !f.contains("EXT-X-MAP") && f.contains("#EXT-X-VERSION:3\n")
    );
}
#[test]
fn select_container_cases() {
    for (configured, typ, codec, enc, want) in [
        (
            ContainerFormat::Auto,
            MediaType::Video,
            CodecId::AVC,
            EncryptionMethod::None,
            ContainerFormat::MpegTs,
        ),
        (
            ContainerFormat::Auto,
            MediaType::Video,
            CodecId::HEVC,
            EncryptionMethod::None,
            ContainerFormat::Fmp4,
        ),
        (
            ContainerFormat::Auto,
            MediaType::Video,
            CodecId::VP9,
            EncryptionMethod::None,
            ContainerFormat::Fmp4,
        ),
        (
            ContainerFormat::Auto,
            MediaType::Audio,
            CodecId::AAC,
            EncryptionMethod::None,
            ContainerFormat::MpegTs,
        ),
        (
            ContainerFormat::Fmp4,
            MediaType::Video,
            CodecId::AVC,
            EncryptionMethod::None,
            ContainerFormat::Fmp4,
        ),
        (
            ContainerFormat::MpegTs,
            MediaType::Video,
            CodecId::HEVC,
            EncryptionMethod::None,
            ContainerFormat::MpegTs,
        ),
        (
            ContainerFormat::Auto,
            MediaType::Video,
            CodecId::AVC,
            EncryptionMethod::SampleAesCenc,
            ContainerFormat::Fmp4,
        ),
    ] {
        assert_eq!(
            select_container_for_tracks(
                configured,
                &[Track {
                    media_type: typ,
                    codec_id: codec,
                    ..Default::default()
                }],
                enc
            ),
            want
        );
    }
    assert_eq!(
        select_container_for_tracks(ContainerFormat::Auto, &[], EncryptionMethod::None),
        ContainerFormat::MpegTs
    );
    let tracks = [Track {
        media_type: MediaType::Audio,
        codec_id: CodecId::FLAC,
        ..Default::default()
    }];
    assert_eq!(
        select_container_for_tracks(ContainerFormat::Auto, &tracks, EncryptionMethod::None),
        ContainerFormat::Fmp4
    );
    assert_eq!(
        select_container_for_tracks(ContainerFormat::MpegTs, &tracks, EncryptionMethod::None),
        ContainerFormat::MpegTs
    );
}
#[test]
fn transcode_playlists() {
    let token = "qh720r3000";
    let v = Track {
        media_type: MediaType::Video,
        transcode_token: token.into(),
        ..Default::default()
    };
    let a = Track {
        media_type: MediaType::Audio,
        index: 1,
        transcode_token: token.into(),
        ..Default::default()
    };
    let mut set = PlaylistSet {
        tracks: vec![Some(v), Some(a)],
        media_type_vod: true,
        presentation_end: true,
        ..Default::default()
    };
    let ds = durations(&[(0, 2, 4000, false), (2, 1, 4000, false)]);
    assert_eq!(build(&set,&ds,ContainerFormat::MpegTs),"#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-ALLOW-CACHE:YES\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-VERSION:3\n#EXT-X-MEDIA-SEQUENCE:1\n#EXTINF:4.000,\nseg-1-v1-a2-qh720r3000.ts\n#EXTINF:4.000,\nseg-2-v1-a2-qh720r3000.ts\n#EXTINF:4.000,\nseg-3-v1-a2-qh720r3000.ts\n#EXT-X-ENDLIST\n");
    assert_eq!(build(&set,&ds,ContainerFormat::Fmp4),"#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-ALLOW-CACHE:YES\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-VERSION:6\n#EXT-X-MEDIA-SEQUENCE:1\n#EXT-X-MAP:URI=\"init-v1-a2-qh720r3000.mp4\"\n#EXTINF:4.000,\nseg-1-v1-a2-qh720r3000.m4s\n#EXTINF:4.000,\nseg-2-v1-a2-qh720r3000.m4s\n#EXTINF:4.000,\nseg-3-v1-a2-qh720r3000.m4s\n#EXT-X-ENDLIST\n");
    set.tracks = vec![Some(Track {
        media_type: MediaType::Subtitle,
        index: 2,
        embedded_subtitle: true,
        transcode_token: token.into(),
        ..Default::default()
    })];
    let ds = durations(&[(0, 1, 4000, false), (1, 1, 4000, false)]);
    for c in [ContainerFormat::MpegTs, ContainerFormat::Fmp4] {
        let s = build(&set, &ds, c);
        assert!(s.contains("#EXT-X-VERSION:3\n") && !s.contains("EXT-X-MAP"));
        for part in ["seg-1-t3-qh720r3000.vtt\n", "seg-2-t3-qh720r3000.vtt\n"] {
            assert!(s.contains(part));
        }
    }
}
#[test]
fn container_track_combinations_and_index_errors() {
    let avc = Track {
        media_type: MediaType::Video,
        codec_id: CodecId::AVC,
        ..Default::default()
    };
    let hevc = Track {
        codec_id: CodecId::HEVC,
        ..avc.clone()
    };
    let aac = Track {
        media_type: MediaType::Audio,
        codec_id: CodecId::AAC,
        ..Default::default()
    };
    let flac = Track {
        codec_id: CodecId::FLAC,
        ..aac.clone()
    };
    let sub = Track {
        media_type: MediaType::Subtitle,
        codec_id: CodecId::WebVTT,
        ..Default::default()
    };
    for (conf, tracks, want) in [
        (
            ContainerFormat::Auto,
            vec![avc.clone(), aac.clone()],
            ContainerFormat::MpegTs,
        ),
        (
            ContainerFormat::Auto,
            vec![avc.clone(), flac.clone()],
            ContainerFormat::Fmp4,
        ),
        (
            ContainerFormat::Auto,
            vec![flac.clone()],
            ContainerFormat::Fmp4,
        ),
        (
            ContainerFormat::Auto,
            vec![hevc, aac.clone()],
            ContainerFormat::Fmp4,
        ),
        (
            ContainerFormat::MpegTs,
            vec![avc.clone(), flac],
            ContainerFormat::MpegTs,
        ),
        (ContainerFormat::Fmp4, vec![avc, aac], ContainerFormat::Fmp4),
        (ContainerFormat::Auto, vec![sub], ContainerFormat::MpegTs),
        (ContainerFormat::Auto, vec![], ContainerFormat::MpegTs),
    ] {
        assert_eq!(
            select_container_for_tracks(conf, &tracks, EncryptionMethod::None),
            want
        );
    }
    let conf = Config::default();
    let set = PlaylistSet::default();
    let empty = SegmentDurations::default();
    let mut p = IndexParams {
        conf: &conf,
        base_url: "",
        segments_base_url: "",
        container: ContainerFormat::MpegTs,
        set: &set,
        durations: &empty,
        max_segment_duration: 4000,
        encryption: EncryptionMethod::None,
    };
    assert_eq!(
        build_index_playlist(&p).unwrap_err(),
        "hls: no segment durations"
    );
    p.encryption = EncryptionMethod::Aes128;
    assert_eq!(
        build_index_playlist(&p).unwrap_err(),
        "hls: encrypted playlists not implemented"
    );
}
