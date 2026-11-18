//! Tests for the Probe-only helpers: track_name (the ffprobe-style short name
//! the DTO calls CodecName) and channel_layout_name (the layout string the DTO
//! calls Layout). Neither is used by the serving path, so they are pure maps.

use super::*;

#[test]
fn track_name_table() {
    let cases: [(&str, CodecId, &str); 24] = [
        ("AVC", CodecId::AVC, "h264"),
        ("HEVC", CodecId::HEVC, "hevc"),
        ("VP8", CodecId::VP8, "vp8"),
        ("VP9", CodecId::VP9, "vp9"),
        ("AV1", CodecId::AV1, "av1"),
        ("AAC", CodecId::AAC, "aac"),
        ("AC3", CodecId::AC3, "ac3"),
        ("EAC3", CodecId::EAC3, "eac3"),
        ("MP3", CodecId::MP3, "mp3"),
        ("DTS", CodecId::DTS, "dts"),
        ("Vorbis", CodecId::Vorbis, "vorbis"),
        ("Opus", CodecId::Opus, "opus"),
        ("FLAC", CodecId::FLAC, "flac"),
        ("WebVTT", CodecId::WebVTT, "webvtt"),
        ("SRT", CodecId::SRT, "subrip"),
        ("ASS", CodecId::ASS, "ass"),
        ("SSA", CodecId::SSA, "ass"),
        ("MovText", CodecId::MovText, "mov_text"),
        ("TTML", CodecId::TTML, "ttml"),
        ("CEA608", CodecId::CEA608, "cea608"),
        ("PGS", CodecId::PGS, "hdmv_pgs_subtitle"),
        ("VobSub", CodecId::VobSub, "dvd_subtitle"),
        ("DVBSub", CodecId::DVBSub, "dvb_subtitle"),
        ("Invalid", CodecId::Invalid, ""),
    ];
    for (name, id, want) in cases {
        assert_eq!(track_name(id), want, "TrackName({name})");
    }
}

#[test]
fn channel_layout_name_table() {
    let cases: [(&str, u64, &str); 12] = [
        ("mono", CH_LAYOUT_MONO, "mono"),
        ("stereo", CH_LAYOUT_STEREO, "stereo"),
        ("surround", CH_LAYOUT_SURROUND, "3.0"),
        ("2.1", CH_LAYOUT_2_1, "2.1"),
        ("4.0", CH_LAYOUT_4POINT0, "4.0"),
        ("2.2", CH_LAYOUT_2_2, "quad(side)"),
        ("5.0", CH_LAYOUT_5POINT0, "5.0"),
        ("5.0(back)", CH_LAYOUT_5POINT0_BACK, "5.0(back)"),
        ("5.1", CH_LAYOUT_5POINT1_BACK, "5.1"),
        ("7.1", CH_LAYOUT_7POINT1_WIDE_BACK, "7.1"),
        ("unknown", 0, ""),
        ("one bit", CH_FRONT_LEFT, ""),
    ];
    for (name, layout, want) in cases {
        assert_eq!(
            channel_layout_name(layout),
            want,
            "ChannelLayoutName({name})"
        );
    }
}
