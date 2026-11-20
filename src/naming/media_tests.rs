//! MediaInfoFormatter mappings, HDR parsing and the language token.

use super::media::*;
use super::pattern::Flavour;
use super::MediaFacts;

fn video(codec: &str, id: Option<&str>) -> MediaFacts {
    MediaFacts {
        video_codec: Some(codec.into()),
        video_codec_id: id.map(String::from),
        ..MediaFacts::default()
    }
}

#[test]
fn video_codecs() {
    let cases: [(&str, Option<&str>, &str, &str, &str); 30] = [
        ("h264", Some("x264"), "", "x264", "x264"),
        ("h264", None, "", "h264", "h264"),
        ("h264", None, "Movie.2010.1080p.AVC-GRP", "AVC", "AVC"),
        (
            "h264",
            None,
            "Movie.2010.1080p.x264-GRP.mkv",
            "x264",
            "x264",
        ),
        ("h264", None, "Movie.2010.H264-GRP", "h264", "h264"),
        ("hevc", Some("x265"), "", "x265", "x265"),
        ("hevc", None, "", "h265", "h265"),
        ("hevc", None, "Show.S01E01.HEVC", "HEVC", "HEVC"),
        ("hevc", None, "Show.S01E01.x265", "x265", "x265"),
        ("vvc", Some("x266"), "", "x266", "vvc"),
        ("vvc", None, "", "h266", "vvc"),
        ("vvc", None, "a.VVC.b", "VVC", "vvc"),
        ("mpeg2video", None, "", "MPEG2", "MPEG2"),
        ("mpeg1video", None, "", "MPEG", "MPEG"),
        ("mpeg4", Some("XVID"), "", "XviD", "XviD"),
        ("mpeg4", Some("xvid"), "", "XviD", "XviD"),
        ("msmpeg4v3", Some("DIV3"), "", "DivX", "DivX"),
        ("mpeg4", Some("DX50"), "", "DivX", "DivX"),
        ("mpeg4", Some("divx"), "", "DivX", "DivX"),
        ("mpeg4", Some("FMP4"), "", "", ""),
        ("vc1", None, "", "VC1", "VC1"),
        ("av1", None, "", "AV1", "AV1"),
        ("vp6f", None, "", "VP6", "VP6"),
        ("vp8", None, "", "VP8", "VP8"),
        ("vp9", None, "", "VP9", "VP9"),
        ("wmv3", None, "", "WMV", "WMV"),
        ("rawvideo", None, "", "", ""),
        ("cinepak", None, "", "", ""),
        ("prores", None, "", "prores", "prores"),
        (" ", None, "", "", ""),
    ];
    for (codec, id, scene, sonarr, radarr) in cases {
        let m = video(codec, id);
        assert_eq!(
            video_codec(&m, scene, Flavour::Sonarr),
            sonarr,
            "{codec} {id:?}"
        );
        assert_eq!(
            video_codec(&m, scene, Flavour::Radarr),
            radarr,
            "{codec} {id:?}"
        );
    }
    assert_eq!(video_codec(&MediaFacts::default(), "", Flavour::Sonarr), "");
}

#[test]
fn audio_codecs() {
    let cases: [(&str, Option<&str>, Option<&str>, &str); 27] = [
        ("truehd", Some("thd+"), None, "TrueHD Atmos"),
        (
            "truehd",
            None,
            Some("Dolby TrueHD + Dolby Atmos"),
            "TrueHD Atmos",
        ),
        ("truehd", None, None, "TrueHD"),
        ("flac", None, None, "FLAC"),
        ("dts", None, Some("DTS:X"), "DTS-X"),
        ("dts", None, Some("DTS-HD MA + DTS:X"), "DTS-X"),
        ("dts", None, Some("DTS-HD MA + DTS:X IMAX"), "DTS-X"),
        ("dts", None, Some("DTS-HD MA"), "DTS-HD MA"),
        ("dts", None, Some("DTS-ES"), "DTS-ES"),
        ("dts", None, Some("DTS-HD HRA"), "DTS-HD HRA"),
        ("dts", None, Some("DTS Express"), "DTS Express"),
        ("dts", None, Some("DTS 96/24"), "DTS 96/24"),
        ("dts", None, None, "DTS"),
        ("eac3", Some("ec+3"), None, "EAC3 Atmos"),
        (
            "eac3",
            None,
            Some("Dolby Digital Plus + Dolby Atmos"),
            "EAC3 Atmos",
        ),
        ("eac3", None, None, "EAC3"),
        ("ac3", None, None, "AC3"),
        ("aac", Some("A_AAC/MPEG4/LC/SBR"), None, "HE-AAC"),
        ("aac", None, Some("HE-AAC"), "HE-AAC"),
        ("aac", None, Some("xHE-AAC"), "xHE-AAC"),
        ("aac", None, Some("LC"), "AAC"),
        ("mp3", None, None, "MP3"),
        ("mp2", None, None, "MP2"),
        ("opus", None, None, "Opus"),
        ("pcm_s16le", None, None, "PCM"),
        ("adpcm_ima_wav", None, None, "PCM"),
        ("vorbis", None, None, "Vorbis"),
    ];
    for (codec, id, profile, want) in cases {
        let m = MediaFacts {
            audio_codec: Some(codec.into()),
            audio_codec_id: id.map(String::from),
            audio_profile: profile.map(String::from),
            ..MediaFacts::default()
        };
        assert_eq!(audio_codec(&m), want, "{codec} {id:?} {profile:?}");
    }
    for (codec, want) in [
        ("wmav1", "WMA"),
        ("wmav2", "WMA"),
        ("wmapro", "WMA"),
        ("alac", "alac"),
        ("", ""),
    ] {
        let m = MediaFacts {
            audio_codec: Some(codec.into()),
            ..MediaFacts::default()
        };
        assert_eq!(audio_codec(&m), want);
    }
    assert_eq!(audio_codec(&MediaFacts::default()), "");
}

#[test]
fn channels_and_depth() {
    let cases = [
        (None, ""),
        (Some(0), ""),
        (Some(1), "1.0"),
        (Some(2), "2.0"),
        (Some(3), "2.1"),
        (Some(4), "4.0"),
        (Some(5), "5.0"),
        (Some(6), "5.1"),
        (Some(7), "6.1"),
        (Some(8), "7.1"),
        (Some(10), "10.0"),
    ];
    for (n, want) in cases {
        let m = MediaFacts {
            audio_channels: n,
            ..MediaFacts::default()
        };
        assert_eq!(audio_channels(&m), want, "{n:?}");
    }
    for (d, want) in [
        (None, "8"),
        (Some(0), "8"),
        (Some(10), "10"),
        (Some(12), "12"),
    ] {
        let m = MediaFacts {
            bit_depth: d,
            ..MediaFacts::default()
        };
        assert_eq!(bit_depth(&m), want);
    }
}

#[test]
fn hdr_types() {
    let cases = [
        (None, "", "", ""),
        (Some(""), "", "", ""),
        (Some("SDR"), "", "", ""),
        (Some("Dolby Vision"), "HDR", "DV", "DV"),
        (Some("DV"), "HDR", "DV", "DV"),
        (Some("Dolby Vision / HDR10"), "HDR", "DV HDR10", "DV HDR10"),
        (
            Some("Dolby Vision, HDR10+"),
            "HDR",
            "DV HDR10Plus",
            "DV HDR10Plus",
        ),
        (Some("Dolby Vision / HLG"), "HDR", "DV HLG", "DV HLG"),
        (Some("Dolby Vision / SDR"), "HDR", "DV SDR", "DV SDR"),
        (Some("HDR10"), "HDR", "HDR10", "HDR10"),
        (Some("HDR10+"), "HDR", "HDR10Plus", "HDR10Plus"),
        (Some("HDR10Plus"), "HDR", "HDR10Plus", "HDR10Plus"),
        (Some("HLG"), "HDR", "HLG", "HLG"),
        (Some("PQ"), "HDR", "PQ", "PQ"),
        (Some("something else"), "HDR", "HDR", ""),
    ];
    for (text, range, sonarr, radarr) in cases {
        let m = MediaFacts {
            hdr_format: text.map(String::from),
            ..MediaFacts::default()
        };
        assert_eq!(dynamic_range(&m), range, "{text:?}");
        assert_eq!(dynamic_range_type(&m, Flavour::Sonarr), sonarr, "{text:?}");
        assert_eq!(dynamic_range_type(&m, Flavour::Radarr), radarr, "{text:?}");
    }
}

fn langs(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn language_token() {
    let cases: [(&[&str], Option<&str>, bool, &str); 16] = [
        (&["eng"], None, true, ""),
        (&["eng"], None, false, "[EN]"),
        (&["eng", "deu"], None, true, "[EN+DE]"),
        (&["en-US", "fr-FR"], None, false, "[EN+FR]"),
        (&["eng", "en", "English"], None, false, "[EN+English]"),
        (&["und", "", " ", "spa"], None, false, "[ES]"),
        (&["und"], None, false, ""),
        (&[], None, false, ""),
        (&["eng", "nld", "deu"], Some("DE"), false, "[DE]"),
        (&["eng", "nld", "deu"], Some("NL+EN"), false, "[NL+EN]"),
        (&["eng", "nld", "deu"], Some("-NL"), false, "[EN+DE]"),
        (&["eng", "nld", "deu"], Some("DE+"), false, "[DE+--]"),
        (
            &["eng", "nld", "deu"],
            Some("EN+NL+DE+"),
            false,
            "[EN+NL+DE]",
        ),
        (&["eng", "nld", "deu"], Some("de"), false, ""),
        (&["eng", "nld"], Some("EN"), true, ""),
        (&[" fre "], None, false, "[FR]"),
    ];
    for (list, filter, skip, want) in cases {
        assert_eq!(
            languages_token(&langs(list), filter, skip, Flavour::Sonarr),
            want,
            "{list:?} {filter:?}"
        );
    }
    assert_eq!(
        languages_token(&langs(&["khk", "mvf"]), None, false, Flavour::Radarr),
        "[MN]"
    );
    assert_eq!(
        languages_token(&langs(&["khk"]), None, false, Flavour::Sonarr),
        "[khk]"
    );
}

#[test]
fn radarr_iso_lookup() {
    let cases = [
        ("fr", Some("French")),
        ("FR", Some("French")),
        ("de", Some("German")),
        ("ger", Some("German")),
        ("deu", Some("German")),
        ("jp", None),
        ("ja", Some("Japanese")),
        ("cn", Some("Chinese")),
        ("zh", Some("Chinese")),
        ("pt", Some("Portuguese")),
        ("pt-br", Some("PortugueseBR")),
        ("pt-xx", None),
        ("es-mx", Some("SpanishLatino")),
        ("nb", Some("Norwegian")),
        ("no", Some("Norwegian")),
        ("khk", Some("Mongolian")),
        ("abcd", None),
    ];
    for (code, want) in cases {
        assert_eq!(radarr_language(code), want, "{code}");
    }
}

#[test]
fn hdr_parse_variants() {
    assert_eq!(parse_hdr(Some("none")), Hdr::None);
    assert_eq!(parse_hdr(Some("DoVi")), Hdr::DolbyVision);
    assert_eq!(parse_hdr(Some("SMPTE2084")), Hdr::Pq10);
    assert_eq!(parse_hdr(Some("hdr10 plus")), Hdr::Hdr10Plus);
}
