use super::{
    bad_request, RequestClass, RequestDesc, REQ_FLAG_PARSE_ALL_CLIPS, REQ_FLAG_SINGLE_TRACK,
    REQ_FLAG_TIME_DEPENDENT_ON_LIVE,
};
use crate::{
    error::Result,
    gofmt, hls,
    media::{self, CodecId},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proto {
    Hls,
    HlsFmp4,
    Dash,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    HlsMaster,
    HlsIndex,
    HlsIframes,
    HlsTs,
    HlsFmp4,
    HlsInit,
    HlsEncryptionKey,
    HlsVtt,
    /// `seg-K-tN.ass`: the `Dialogue:` rows of an ASS/SSA track that start
    /// in segment K (`Engine::ass_segment_body`).
    HlsAss,
    DashManifest,
    DashInit,
    DashFragment,
    DashWebmInit,
    DashWebmFragment,
    DashVtt,
    DashTtml,
    Attachment,
    SubtitleAss,
    /// `sub-tN-head.ass`: the document head of an ASS/SSA track, from its
    /// CodecPrivate.
    SubtitleAssHead,
    SubtitlePgs,
}
const EXPECT_SEGMENT: u32 = 1;
const MULTI_STREAMS: u32 = 2;
const ALLOW_CLIP: u32 = 4;
fn match_name<'a>(name: &'a [u8], prefix: &[u8], suffix: &[u8]) -> Option<&'a [u8]> {
    name.strip_prefix(prefix)?.strip_suffix(suffix)
}
fn mask(ids: &[CodecId]) -> u64 {
    ids.iter().fold(0, |v, &id| v | media::codec_flag(id))
}

/// Go's selectHLSDescriptor/selectDASHDescriptor take the file name as a Go
/// string, so a name that is not valid UTF-8 still matches every ASCII prefix
/// and suffix and reaches the tokenizer as raw bytes. The name is therefore a
/// byte slice here too, and the error messages quote its bytes with `%q`.
pub fn select_descriptor(proto: Proto, name: &[u8]) -> Result<(Kind, &[u8], u32, RequestDesc)> {
    if proto != Proto::Dash {
        use hls::RequestKind as H;
        let found = if let Some(r) = match_name(name, b"seg", b".ts") {
            Some((Kind::HlsTs, r, EXPECT_SEGMENT, H::TsSegment))
        } else if let Some(r) = match_name(name, b"seg", b".m4s") {
            Some((Kind::HlsFmp4, r, EXPECT_SEGMENT, H::Fmp4Segment))
        } else if let Some(r) = match_name(name, b"seg", b".vtt") {
            Some((Kind::HlsVtt, r, EXPECT_SEGMENT, H::VttSegment))
        } else if let Some(r) = match_name(name, b"seg", b".ass") {
            Some((Kind::HlsAss, r, EXPECT_SEGMENT, H::VttSegment))
        } else if let Some(n) = name.strip_suffix(b".m3u8") {
            if let Some(r) = n.strip_prefix(b"index") {
                Some((Kind::HlsIndex, r, 0, H::Index))
            } else if let Some(r) = n.strip_prefix(b"iframes") {
                Some((Kind::HlsIframes, r, 0, H::Iframes))
            } else if let Some(r) = n.strip_prefix(b"master") {
                Some((Kind::HlsMaster, r, MULTI_STREAMS, H::Master))
            } else {
                return Err(bad_request(format!(
                    "unidentified m3u8 request {}",
                    gofmt::quote_bytes(name)
                )));
            }
        } else if let Some(r) = match_name(name, b"encryption", b".key") {
            Some((Kind::HlsEncryptionKey, r, 0, H::EncryptionKey))
        } else {
            match_name(name, b"init", b".mp4").map(|r| (Kind::HlsInit, r, ALLOW_CLIP, H::Fmp4Init))
        };
        if let Some((kind, rest, flags, desc)) = found {
            let mut desc: RequestDesc = hls::descriptor(desc).into();
            if kind == Kind::HlsEncryptionKey {
                desc.codecs_mask = hls::supported_codecs_ts();
            }
            return Ok((kind, rest, flags, desc));
        }
    } else {
        let mp4 = mask(&[
            CodecId::AVC,
            CodecId::HEVC,
            CodecId::AAC,
            CodecId::AC3,
            CodecId::EAC3,
            CodecId::MP3,
            CodecId::DTS,
            CodecId::FLAC,
        ]);
        let webm = mask(&[
            CodecId::VP8,
            CodecId::VP9,
            CodecId::AV1,
            CodecId::Vorbis,
            CodecId::Opus,
        ]);
        let subtitle = media::codec_flag(CodecId::WebVTT);
        let make = |flags, parse_type, class, codecs_mask, timescale| RequestDesc {
            flags,
            parse_type,
            class,
            codecs_mask,
            timescale,
        };
        let fragment = media::PARSE_FLAG_FRAMES_ALL | media::PARSE_FLAG_INITIAL_PTS_DELAY;
        let subparse = media::PARSE_FLAG_FRAMES_ALL | media::PARSE_FLAG_EXTRA_DATA;
        if let Some(r) = match_name(name, b"fragment", b".m4s") {
            return Ok((
                Kind::DashFragment,
                r,
                EXPECT_SEGMENT,
                make(
                    REQ_FLAG_SINGLE_TRACK,
                    fragment,
                    RequestClass::Segment,
                    mp4,
                    media::DASH_TIMESCALE,
                ),
            ));
        }
        if let Some(r) = match_name(name, b"init", b".mp4") {
            return Ok((
                Kind::DashInit,
                r,
                ALLOW_CLIP,
                make(
                    REQ_FLAG_SINGLE_TRACK,
                    media::PARSE_BASIC_METADATA_ONLY | media::PARSE_FLAG_SAVE_RAW_ATOMS,
                    RequestClass::Other,
                    mp4,
                    media::DASH_TIMESCALE,
                ),
            ));
        }
        if let Some(r) = match_name(name, b"fragment", b".webm") {
            return Ok((
                Kind::DashWebmFragment,
                r,
                EXPECT_SEGMENT,
                make(
                    REQ_FLAG_SINGLE_TRACK,
                    fragment,
                    RequestClass::Segment,
                    webm,
                    media::DASH_TIMESCALE,
                ),
            ));
        }
        if let Some(r) = match_name(name, b"init", b".webm") {
            return Ok((
                Kind::DashWebmInit,
                r,
                ALLOW_CLIP,
                make(
                    REQ_FLAG_SINGLE_TRACK,
                    media::PARSE_BASIC_METADATA_ONLY,
                    RequestClass::Other,
                    webm,
                    media::DASH_TIMESCALE,
                ),
            ));
        }
        if let Some(r) = match_name(name, b"manifest", b".mpd") {
            return Ok((
                Kind::DashManifest,
                r,
                MULTI_STREAMS,
                make(
                    REQ_FLAG_TIME_DEPENDENT_ON_LIVE,
                    media::PARSE_FLAG_DURATION_LIMITS_AND_TOTAL_SIZE
                        | media::PARSE_FLAG_INITIAL_PTS_DELAY
                        | media::PARSE_FLAG_CODEC_NAME,
                    RequestClass::Manifest,
                    mp4 | webm | subtitle,
                    media::DASH_TIMESCALE,
                ),
            ));
        }
        if let Some(r) = match_name(name, b"fragment", b".ttml") {
            return Ok((
                Kind::DashTtml,
                r,
                EXPECT_SEGMENT,
                make(
                    REQ_FLAG_SINGLE_TRACK,
                    subparse,
                    RequestClass::Segment,
                    subtitle,
                    1000,
                ),
            ));
        }
        if let Some(r) = match_name(name, b"sub", b".vtt") {
            return Ok((
                Kind::DashVtt,
                r,
                ALLOW_CLIP,
                make(
                    REQ_FLAG_SINGLE_TRACK | REQ_FLAG_PARSE_ALL_CLIPS,
                    subparse,
                    RequestClass::Other,
                    subtitle,
                    1000,
                ),
            ));
        }
    }
    Err(bad_request(format!(
        "unidentified request {}",
        gofmt::quote_bytes(name)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn descriptor_selection() {
        for (proto, name, kind, rest, flags, class) in [
            (
                Proto::Hls,
                "seg-1-v1-a1.ts",
                Kind::HlsTs,
                "-1-v1-a1",
                1,
                RequestClass::Segment,
            ),
            (
                Proto::HlsFmp4,
                "seg-1-v1.m4s",
                Kind::HlsFmp4,
                "-1-v1",
                1,
                RequestClass::Segment,
            ),
            (
                Proto::Hls,
                "seg-1-t1.vtt",
                Kind::HlsVtt,
                "-1-t1",
                1,
                RequestClass::Segment,
            ),
            (
                Proto::Hls,
                "master.m3u8",
                Kind::HlsMaster,
                "",
                2,
                RequestClass::Other,
            ),
            (
                Proto::Hls,
                "index-v1.m3u8",
                Kind::HlsIndex,
                "-v1",
                0,
                RequestClass::Manifest,
            ),
            (
                Proto::Hls,
                "iframes-v1.m3u8",
                Kind::HlsIframes,
                "-v1",
                0,
                RequestClass::Other,
            ),
            (
                Proto::Hls,
                "init-v1.mp4",
                Kind::HlsInit,
                "-v1",
                4,
                RequestClass::Other,
            ),
            (
                Proto::Dash,
                "manifest.mpd",
                Kind::DashManifest,
                "",
                2,
                RequestClass::Manifest,
            ),
            (
                Proto::Dash,
                "fragment-1-v1.m4s",
                Kind::DashFragment,
                "-1-v1",
                1,
                RequestClass::Segment,
            ),
            (
                Proto::Dash,
                "init-v1.webm",
                Kind::DashWebmInit,
                "-v1",
                4,
                RequestClass::Other,
            ),
            (
                Proto::Dash,
                "fragment-1-v1.webm",
                Kind::DashWebmFragment,
                "-1-v1",
                1,
                RequestClass::Segment,
            ),
            (
                Proto::Dash,
                "fragment-1-t1.ttml",
                Kind::DashTtml,
                "-1-t1",
                1,
                RequestClass::Segment,
            ),
            (
                Proto::Dash,
                "sub-t1.vtt",
                Kind::DashVtt,
                "-t1",
                4,
                RequestClass::Other,
            ),
        ] {
            let got = select_descriptor(proto, name.as_bytes()).unwrap();
            assert_eq!(
                (got.0, got.1, got.2, got.3.class),
                (kind, rest.as_bytes(), flags, class),
                "{name}"
            );
        }
        assert_eq!(
            select_descriptor(Proto::Hls, b"other.m3u8")
                .unwrap_err()
                .message(),
            "unidentified m3u8 request \"other.m3u8\""
        );
        assert_eq!(
            select_descriptor(Proto::Dash, b"bad.xyz")
                .unwrap_err()
                .message(),
            "unidentified request \"bad.xyz\""
        );
    }
    #[test]
    fn encryption_and_dash_masks() {
        let (_, _, _, key) = select_descriptor(Proto::Hls, b"encryption.key").unwrap();
        assert_eq!(key.codecs_mask, hls::supported_codecs_ts());
        let (_, _, _, manifest) = select_descriptor(Proto::Dash, b"manifest.mpd").unwrap();
        assert_ne!(manifest.codecs_mask & media::codec_flag(CodecId::VP9), 0);
        assert_ne!(manifest.codecs_mask & media::codec_flag(CodecId::WebVTT), 0);
        let (_, _, _, init) = select_descriptor(Proto::Dash, b"init.mp4").unwrap();
        assert_eq!(init.codecs_mask & media::codec_flag(CodecId::WebVTT), 0);
        assert_ne!(init.parse_type & media::PARSE_FLAG_SAVE_RAW_ATOMS, 0);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackSelection {
    pub masks: [media::TrackMask; media::MEDIA_TYPE_COUNT],
    pub default_audio: u32,
    pub default_subtitle: u32,
    pub explicit: bool,
}
impl TrackSelection {
    pub fn new(multi: bool) -> Self {
        let mut result = Self {
            masks: Default::default(),
            default_audio: 0,
            default_subtitle: 0,
            explicit: false,
        };
        for mask in &mut result.masks {
            if multi {
                media::track_mask_set_all(mask);
            } else {
                media::track_mask_set_bit(mask, 0);
            }
        }
        result
    }
}
fn skip_dash(s: &[u8]) -> &[u8] {
    s.strip_prefix(b"-").unwrap_or(s)
}
fn uint_token(s: &[u8]) -> Option<(u32, &[u8])> {
    let n = s.iter().take_while(|b| b.is_ascii_digit()).count();
    if n == 0 {
        return None;
    }
    let value = s[..n].iter().fold(0u32, |v, b| {
        v.wrapping_mul(10).wrapping_add((b - b'0') as u32)
    });
    Some((value, &s[n..]))
}
pub fn parse_segment_index(input: &[u8]) -> Result<(u32, &[u8])> {
    let input = skip_dash(input);
    let (v, rest) = uint_token(input)
        .filter(|x| x.0 > 0)
        .ok_or_else(|| bad_request("failed to parse segment index"))?;
    let mut segment = v - 1;
    let mut rest = skip_dash(rest);
    if let Some(r) = rest.strip_prefix(b"i") {
        let (shift, r) = uint_token(r)
            .filter(|x| x.0 > 0)
            .ok_or_else(|| bad_request("failed to parse segment index shift"))?;
        segment = segment.wrapping_add(shift);
        rest = skip_dash(r);
    }
    Ok((segment, rest))
}
pub fn parse_clip_index(input: &[u8]) -> Result<(u32, &[u8])> {
    let (v, rest) = input
        .get(1..)
        .and_then(uint_token)
        .filter(|x| x.0 > 0)
        .ok_or_else(|| bad_request("failed to parse clip index"))?;
    Ok((v - 1, skip_dash(rest)))
}
pub fn parse_track_tokens<'a>(mut s: &'a [u8], selection: &mut TrackSelection) -> Result<&'a [u8]> {
    let mut cleared = false;
    while !s.is_empty() {
        if s.starts_with(b"da") || s.starts_with(b"dt") {
            let default_audio = s.starts_with(b"da");
            let original = s;
            let (index, rest) = uint_token(&s[2..])
                .filter(|(n, _)| *n > 0 && *n <= media::MAX_TRACK_COUNT as u32)
                .ok_or_else(|| {
                    bad_request(format!(
                        "failed to parse default {} track in {}",
                        if default_audio { "audio" } else { "subtitle" },
                        gofmt::quote_bytes(original)
                    ))
                })?;
            if default_audio {
                selection.default_audio = index;
            } else {
                selection.default_subtitle = index;
            }
            s = rest;
        } else {
            let mt = match s[0] {
                b'v' => 0,
                b'a' => 1,
                b't' => 2,
                _ => return Ok(s),
            };
            if !cleared {
                cleared = true;
                selection.explicit = true;
                selection.masks = Default::default();
            }
            s = &s[1..];
            let (index, rest) = uint_token(s).unwrap_or((0, s));
            s = rest;
            if index == 0 {
                media::track_mask_set_all(&mut selection.masks[mt]);
            } else if index <= media::MAX_TRACK_COUNT as u32 {
                media::track_mask_set_bit(&mut selection.masks[mt], index - 1);
            }
        }
        if s.is_empty() {
            break;
        }
        if let Some(rest) = s.strip_prefix(b"-") {
            s = rest;
        } else {
            return Ok(s);
        }
    }
    Ok(b"")
}

#[cfg(test)]
mod token_tests {
    use super::*;
    #[test]
    fn segment_and_clip_tokens() {
        assert_eq!(
            parse_segment_index(b"-2-i3-v1").unwrap(),
            (4, b"v1".as_slice())
        );
        assert!(parse_segment_index(b"-0-v1").is_err());
        assert!(parse_segment_index(b"-1-i0").is_err());
        assert_eq!(parse_clip_index(b"c2-v1").unwrap(), (1, b"v1".as_slice()));
        assert!(parse_clip_index(b"c0").is_err());
    }
    #[test]
    fn tracks_and_defaults() {
        let mut selection = TrackSelection::new(false);
        assert_eq!(
            parse_track_tokens(b"v2-a1-t-da1-dt2-x3", &mut selection).unwrap(),
            b"x3".as_slice()
        );
        assert!(media::track_mask_is_bit_set(&selection.masks[0], 1));
        assert!(!media::track_mask_is_bit_set(&selection.masks[0], 0));
        assert!(media::track_mask_is_bit_set(&selection.masks[1], 0));
        assert_eq!(
            media::track_mask_get_set_bits(&selection.masks[2]),
            media::MAX_TRACK_COUNT as u32
        );
        assert_eq!(
            (selection.default_audio, selection.default_subtitle),
            (1, 2)
        );
        let mut defaults = TrackSelection::new(false);
        assert_eq!(parse_track_tokens(b"da2", &mut defaults).unwrap(), b"");
        assert!(!defaults.explicit);
        assert!(media::track_mask_is_bit_set(&defaults.masks[0], 0));
        assert!(parse_track_tokens(b"dt0", &mut defaults).is_err());
    }
}

fn is_track_token(s: &[u8]) -> bool {
    s.first().is_some_and(|b| matches!(b, b'v' | b'a' | b't'))
        || s.starts_with(b"da")
        || s.starts_with(b"dt")
}
pub fn parse_sequence_selectors<'a>(
    mut s: &'a [u8],
    selection: &mut TrackSelection,
) -> Result<&'a [u8]> {
    let mut ids = 0;
    loop {
        if let Some(rest) = s.strip_prefix(b"f") {
            let bytes = rest;
            if bytes.first().is_none_or(|b| !(b'1'..=b'9').contains(b)) {
                return Err(bad_request("missing index following sequence selector"));
            }
            let mut n = (bytes[0] - b'0') as u32;
            let mut consumed = 1;
            if bytes.get(1).is_some_and(u8::is_ascii_digit) {
                n = n * 10 + (bytes[1] - b'0') as u32;
                consumed = 2;
                if n > 32 {
                    return Err(bad_request("sequence index too big"));
                }
            }
            s = &rest[consumed..];
        } else if let Some(rest) = s.strip_prefix(b"s") {
            ids += 1;
            if ids > 4 {
                return Err(bad_request("too many sequence ids"));
            }
            let end = rest.iter().position(|&b| b == b'-').unwrap_or(rest.len());
            s = &rest[end..];
        } else {
            return Ok(s);
        }
        s = skip_dash(s);
        if is_track_token(s) {
            s = parse_track_tokens(s, selection)?;
        }
        if !s.starts_with(b"f") && !s.starts_with(b"s") {
            return Ok(s);
        }
    }
}

#[cfg(test)]
mod sequence_tests {
    use super::*;
    #[test]
    fn validates_sequence_selectors() {
        let mut selection = TrackSelection::new(false);
        assert_eq!(
            parse_sequence_selectors(b"f2-v1-sname-a2-x3", &mut selection).unwrap(),
            b"x3".as_slice()
        );
        assert!(!media::track_mask_is_bit_set(&selection.masks[0], 0));
        assert!(media::track_mask_is_bit_set(&selection.masks[1], 1));
        assert!(parse_sequence_selectors(b"f0", &mut selection).is_err());
        assert!(parse_sequence_selectors(b"f33", &mut selection).is_err());
        assert!(parse_sequence_selectors(b"sa-sb-sc-sd-se", &mut selection).is_err());
    }
}

pub fn parse_decimal(s: &[u8]) -> Result<usize> {
    if s.is_empty() {
        return Err(super::not_found("no number in the route"));
    }
    if !s.iter().all(|b| b.is_ascii_digit()) {
        return Err(super::not_found(format!(
            "{} is not a number",
            gofmt::quote_bytes(s)
        )));
    }
    // Every byte is an ASCII digit, so the slice is valid UTF-8.
    let text = std::str::from_utf8(s).expect("digits are UTF-8");
    let n = text
        .parse::<u64>()
        .ok()
        .filter(|&v| v <= i64::MAX as u64)
        .ok_or_else(|| super::not_found(format!("{} is out of range", gofmt::quote_bytes(s))))?;
    usize::try_from(n)
        .map_err(|_| super::not_found(format!("{} is out of range", gofmt::quote_bytes(s))))
}
pub fn parse_subtitle_track_index(rest: &[u8]) -> Result<usize> {
    let digits = rest.strip_prefix(b"-t").ok_or_else(|| {
        super::not_found(format!(
            "{} is not a subtitle track",
            gofmt::quote_bytes(rest)
        ))
    })?;
    let n = parse_decimal(digits)?;
    if n == 0 {
        return Err(super::not_found("subtitle track 0 does not exist"));
    }
    Ok(n)
}
#[cfg(test)]
mod decimal_tests {
    use super::*;
    #[test]
    fn attachment_and_subtitle_numbers() {
        for (s, n) in [("0", 0), ("12", 12), ("0001", 1)] {
            assert_eq!(parse_decimal(s.as_bytes()).unwrap(), n);
        }
        for s in [
            "",
            "x",
            "-1",
            "+1",
            "1.ttf",
            "1-v1",
            "99999999999999999999999",
        ] {
            let e = parse_decimal(s.as_bytes()).unwrap_err();
            assert_eq!(super::super::status_code(&e), 404);
        }
        assert_eq!(parse_subtitle_track_index(b"-t1").unwrap(), 1);
        for s in ["-t0", "t1", "-t-1", "-tx"] {
            assert_eq!(
                super::super::status_code(&parse_subtitle_track_index(s.as_bytes()).unwrap_err()),
                404
            );
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub tracks: TrackSelection,
    pub segment_index: u32,
    pub clip_index: u32,
    pub version: u32,
    pub transcode: Option<crate::transcode::spec::Spec>,
    pub audio_transcode: Option<crate::transcode::spec::AudioSpec>,
}
fn transcode_kind(proto: Proto, kind: Kind) -> bool {
    match kind {
        Kind::HlsMaster | Kind::HlsIndex | Kind::HlsVtt | Kind::HlsAss => proto != Proto::Dash,
        Kind::HlsTs => proto == Proto::Hls,
        Kind::HlsFmp4 | Kind::HlsInit => proto == Proto::HlsFmp4,
        _ => false,
    }
}
fn audio_transcode_kind(proto: Proto, kind: Kind) -> bool {
    proto == Proto::HlsFmp4
        && matches!(
            kind,
            Kind::HlsMaster | Kind::HlsIndex | Kind::HlsFmp4 | Kind::HlsInit
        )
}
pub fn tokenize(rest: &[u8], flags: u32, proto: Proto, kind: Kind) -> Result<Tokens> {
    let mut out = Tokens {
        tracks: TrackSelection::new(flags & MULTI_STREAMS != 0),
        segment_index: 0,
        clip_index: u32::MAX,
        version: 0,
        transcode: None,
        audio_transcode: None,
    };
    let mut s = rest;
    if flags & EXPECT_SEGMENT != 0 {
        let (index, next) = parse_segment_index(s)?;
        out.segment_index = index;
        s = next;
    } else {
        s = skip_dash(s);
    }
    if s.starts_with(b"c") && flags & ALLOW_CLIP != 0 {
        let (index, next) = parse_clip_index(s)?;
        out.clip_index = index;
        s = next;
    }
    if s.starts_with(b"f") || s.starts_with(b"s") {
        s = parse_sequence_selectors(s, &mut out.tracks)?;
    }
    if is_track_token(s) {
        s = parse_track_tokens(s, &mut out.tracks)?;
    }
    if s.starts_with(b"q") {
        let (token, next) = s
            .iter()
            .position(|&b| b == b'-')
            .map_or((s, &b""[..]), |i| (&s[..i], &s[i..]));
        if token.starts_with(b"qa") {
            let spec = crate::transcode::spec::parse_audio_token_bytes(token).map_err(|e| {
                bad_request(format!(
                    "failed to parse audio transcode spec in {}: {e}",
                    gofmt::quote_bytes(rest)
                ))
            })?;
            if !audio_transcode_kind(proto, kind) {
                return Err(super::unsupported_format(
                    "audio transcoding is not supported for this request",
                ));
            }
            out.audio_transcode = Some(spec);
        } else {
            let spec = crate::transcode::spec::parse_token_bytes(token).map_err(|e| {
                bad_request(format!(
                    "failed to parse transcode spec in {}: {e}",
                    gofmt::quote_bytes(rest)
                ))
            })?;
            if !transcode_kind(proto, kind) {
                return Err(super::unsupported_format(
                    "transcoding is not supported for this request",
                ));
            }
            if !out.tracks.explicit {
                out.tracks.masks = Default::default();
            }
            out.transcode = Some(spec);
        }
        s = skip_dash(next);
    }
    if s.starts_with(b"p") || s.starts_with(b"l") {
        return Err(bad_request(format!(
            "unsupported token in {}",
            gofmt::quote_bytes(rest)
        )));
    }
    if let Some(next) = s.strip_prefix(b"x") {
        let (v, next) = uint_token(next).filter(|(v, _)| *v > 0).ok_or_else(|| {
            bad_request(format!(
                "failed to parse version in {}",
                gofmt::quote_bytes(rest)
            ))
        })?;
        out.version = v - 1;
        s = skip_dash(next);
    }
    if !s.is_empty() {
        return Err(bad_request(format!(
            "did not consume the whole name {}",
            gofmt::quote_bytes(rest)
        )));
    }
    Ok(out)
}
#[cfg(test)]
mod tokenizer_tests {
    use super::*;
    #[test]
    fn complete_tokens() {
        let t = tokenize(b"-3-i2-v1-a2-x3", 1, Proto::Dash, Kind::DashFragment).unwrap();
        assert_eq!((t.segment_index, t.version), (4, 2));
        assert!(media::track_mask_is_bit_set(&t.tracks.masks[0], 0));
        assert!(media::track_mask_is_bit_set(&t.tracks.masks[1], 1));
        let t = tokenize(b"-qh720r3000", 2, Proto::Hls, Kind::HlsMaster).unwrap();
        assert!(t.transcode.is_some());
        assert_eq!(media::track_mask_get_set_bits(&t.tracks.masks[0]), 0);
        let t = tokenize(b"-a2-qaac2r160", 0, Proto::HlsFmp4, Kind::HlsIndex).unwrap();
        assert!(t.audio_transcode.is_some());
        assert!(media::track_mask_is_bit_set(&t.tracks.masks[1], 1));
        assert_eq!(
            super::super::status_code(
                &tokenize(b"-qh720r3000", 0, Proto::Dash, Kind::DashManifest).unwrap_err()
            ),
            404
        );
        assert_eq!(
            super::super::status_code(
                &tokenize(b"-qaac7r160", 0, Proto::HlsFmp4, Kind::HlsIndex).unwrap_err()
            ),
            400
        );
        assert!(tokenize(b"-x0", 0, Proto::Hls, Kind::HlsIndex).is_err());
        assert!(tokenize(b"-p1", 0, Proto::Hls, Kind::HlsIndex).is_err());
    }
}

/// percent_decode decodes `%XX` escapes in a whole request path the way Go's
/// `url.PathUnescape`/`URL.Path` do: separators stay separators, and `%2F`
/// decodes to a literal `/` (Go keeps the still-escaped form in `RawPath`).
/// A malformed escape is left verbatim here; net/http rejects such a request
/// with 400 before a handler sees it, and the route parser answers 404 first
/// in this layer, so the Authorizer never observes one.
pub fn percent_decode(path: &str) -> Vec<u8> {
    let input = path.as_bytes();
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' {
            if let (Some(a), Some(b)) = (hex_digit(input.get(i + 1)), hex_digit(input.get(i + 2))) {
                out.push(a * 16 + b);
                i += 3;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn hex_digit(b: Option<&u8>) -> Option<u8> {
    match *b? {
        c @ b'0'..=b'9' => Some(c - b'0'),
        c @ b'a'..=b'f' => Some(c - b'a' + 10),
        c @ b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Whether a request path carries a `%` that is not followed by two hex
/// digits. Go's net/http refuses such a request target (400) before
/// `ServeHTTP` runs, so the route parser never sees one; the port is a library
/// whose caller's transport accepts the byte sequence, so `handle_request`
/// answers the same 400 (see `httpx::server`).
pub fn invalid_percent_escape(path: &str) -> bool {
    let input = path.as_bytes();
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' {
            if hex_digit(input.get(i + 1)).is_none() || hex_digit(input.get(i + 2)).is_none() {
                return true;
            }
            i += 3;
            continue;
        }
        i += 1;
    }
    false
}

/// Go's `url.QueryUnescape`: `+` becomes a space and `%XX` is decoded; a
/// malformed escape fails the whole string. Unlike [`percent_decode`], this
/// treats `+` as a space, because Go only uses that rule for query strings.
pub fn query_unescape(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        match input[i] {
            b'%' => {
                let a = hex_digit(input.get(i + 1))?;
                let b = hex_digit(input.get(i + 2))?;
                out.push(a * 16 + b);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Some(out)
}

/// Go's `url.ParseQuery` on the raw query bytes (`r.URL.Query()`): split on
/// `&`, a pair containing `;` is rejected (Go 1.17+), the key and value are
/// percent-decoded (`+` is a space) and a pair whose key or value has a
/// malformed escape is dropped, not the whole query. A missing `=` is an empty
/// value; a repeated key appends in order.
pub fn parse_query(query: &[u8]) -> std::collections::BTreeMap<Vec<u8>, Vec<Vec<u8>>> {
    let mut out = std::collections::BTreeMap::new();
    for pair in query.split(|&b| b == b'&') {
        if pair.is_empty() || pair.contains(&b';') {
            continue;
        }
        let (key, value) = match pair.iter().position(|&b| b == b'=') {
            Some(i) => (&pair[..i], &pair[i + 1..]),
            None => (pair, &b""[..]),
        };
        let (Some(key), Some(value)) = (query_unescape(key), query_unescape(value)) else {
            continue;
        };
        out.entry(key).or_insert_with(Vec::new).push(value);
    }
    out
}

fn unescape_path_segment(segment: &str) -> Option<Vec<u8>> {
    let input = segment.as_bytes();
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' {
            let a = hex_digit(input.get(i + 1))?;
            let b = hex_digit(input.get(i + 2))?;
            out.push(a * 16 + b);
            i += 3;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    Some(out)
}
pub fn split_path(escaped_path: &str) -> Result<(Proto, Vec<u8>, Vec<u8>)> {
    let path = if escaped_path.starts_with('/') {
        escaped_path.to_owned()
    } else {
        format!("/{escaped_path}")
    };
    let raw: Vec<_> = path[1..].split('/').collect();
    if raw.len() != 3 {
        return Err(super::not_found(format!(
            "no location for {}",
            gofmt::quote(&path)
        )));
    }
    let parts: Vec<_> = raw
        .iter()
        .map(|s| {
            unescape_path_segment(s)
                .ok_or_else(|| super::not_found(format!("bad path {}", gofmt::quote(&path))))
        })
        .collect::<Result<_>>()?;
    if parts
        .iter()
        .any(|s| s.is_empty() || s == b"." || s == b".." || s.contains(&0))
    {
        return Err(super::not_found(format!(
            "bad path {}",
            gofmt::quote(&path)
        )));
    }
    let proto = match parts[0].as_slice() {
        b"hls" => Proto::Hls,
        b"hlsfmp4" => Proto::HlsFmp4,
        b"dash" => Proto::Dash,
        _ => {
            return Err(super::not_found(format!(
                "no location for {}",
                gofmt::quote(&path)
            )))
        }
    };
    Ok((proto, parts[1].clone(), parts[2].clone()))
}
#[cfg(test)]
mod path_tests {
    use super::*;
    #[test]
    fn paths_decode_each_component() {
        assert_eq!(
            split_path("hls/a%2Fb/index.m3u8").unwrap(),
            (Proto::Hls, b"a/b".to_vec(), b"index.m3u8".to_vec())
        );
        assert_eq!(split_path("/dash/%ff/manifest.mpd").unwrap().1, vec![255]);
        for path in [
            "/hls/a",
            "/hls/a/b/c",
            "/hls/../index.m3u8",
            "/hls/%00/index.m3u8",
            "/hls/%zz/index.m3u8",
            "/unknown/a/b",
        ] {
            assert_eq!(
                super::super::status_code(&split_path(path).unwrap_err()),
                404
            );
        }
    }
}

#[cfg(test)]
mod query_tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A `%` not followed by two hex digits is exactly what net/http refuses
    /// before the handler runs (Go answers 400 `400 Bad Request`).
    #[test]
    fn malformed_percent_escapes_are_detected() {
        for path in [
            "/hls/%zz/master.m3u8",
            "/hls/a%2/master.m3u8",
            "/hls/%/master.m3u8",
            "/hls/a%2G/master.m3u8",
            "/hls/x/%f",
        ] {
            assert!(invalid_percent_escape(path), "{path}");
        }
        for path in [
            "/hls/100%25.mp4/master.m3u8",
            "/hls/a%2Fb/master.m3u8",
            "/hls/%ff/master.m3u8",
            "/hls/master.m3u8",
        ] {
            assert!(!invalid_percent_escape(path), "{path}");
        }
    }

    fn values(rows: &[(&[u8], &[&[u8]])]) -> BTreeMap<Vec<u8>, Vec<Vec<u8>>> {
        rows.iter()
            .map(|(key, values)| {
                (
                    key.to_vec(),
                    values.iter().map(|v| v.to_vec()).collect::<Vec<_>>(),
                )
            })
            .collect()
    }

    /// The expected rows are Go's `r.URL.Query()` (`url.ParseQuery`, go1.26.2),
    /// captured from the supplied Go server with the same queries. The quirks
    /// are Go's: a pair with `;` or a malformed escape is dropped (not the
    /// whole query), `+` is a space, a missing `=` means an empty value, a
    /// repeated key appends, and an invalid UTF-8 value stays raw bytes.
    #[test]
    fn query_parsing_matches_go_url_values() {
        for (query, want) in [
            (
                b"token=abc&x=1&x=2&flag&empty=&plus=a+b&pct=%41".as_slice(),
                values(&[
                    (b"empty", &[b"".as_slice()][..]),
                    (b"flag", &[b"".as_slice()][..]),
                    (b"pct", &[b"A".as_slice()][..]),
                    (b"plus", &[b"a b".as_slice()][..]),
                    (b"token", &[b"abc".as_slice()][..]),
                    (b"x", &[b"1".as_slice(), b"2".as_slice()][..]),
                ]),
            ),
            (
                b"bad=%zz&good=1".as_slice(),
                values(&[(b"good", &[b"1".as_slice()][..])]),
            ),
            (
                b"semi=a;b&ok=1".as_slice(),
                values(&[(b"ok", &[b"1".as_slice()][..])]),
            ),
            (
                b"=v&k=".as_slice(),
                values(&[(b"", &[b"v".as_slice()][..]), (b"k", &[b"".as_slice()][..])]),
            ),
            (
                b"a=%2B&b=%26&c=%3D".as_slice(),
                values(&[
                    (b"a", &[b"+".as_slice()][..]),
                    (b"b", &[b"&".as_slice()][..]),
                    (b"c", &[b"=".as_slice()][..]),
                ]),
            ),
            (
                b"x=%ff".as_slice(),
                values(&[(b"x", &[b"\xff".as_slice()][..])]),
            ),
            (b"&&&".as_slice(), BTreeMap::new()),
            (
                b"a=b=c".as_slice(),
                values(&[(b"a", &[b"b=c".as_slice()][..])]),
            ),
            (
                b"%zz=1&x=2".as_slice(),
                values(&[(b"x", &[b"2".as_slice()][..])]),
            ),
            (b"x=%4".as_slice(), BTreeMap::new()),
        ] {
            assert_eq!(parse_query(query), want, "query {query:?}");
        }
    }
}

/// A request target after its path and filename grammar have been parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub proto: Proto,
    pub id: Vec<u8>,
    pub kind: Kind,
    pub desc: RequestDesc,
    pub tokens: Option<Tokens>,
    pub attachment_index: usize,
    pub subtitle_index: usize,
}
pub fn parse_route(escaped_path: &str) -> Result<Route> {
    let (proto, id, name) = split_path(escaped_path)?;
    // Every recognized filename token is ASCII, but Go matches them on a byte
    // string: a name that is not valid UTF-8 matches the same prefixes and
    // suffixes and reaches the tokenizer as bytes, whose errors quote them
    // with `%q` (see the non-UTF-8 rows in `route_tests`).
    if let Some(rest) = match_name(&name, b"sub", b"-head.ass") {
        return Ok(Route {
            proto,
            id,
            kind: Kind::SubtitleAssHead,
            desc: RequestDesc::default(),
            tokens: None,
            attachment_index: 0,
            subtitle_index: parse_subtitle_track_index(rest)?,
        });
    }
    if let Some(rest) = match_name(&name, b"sub", b".ass") {
        return Ok(Route {
            proto,
            id,
            kind: Kind::SubtitleAss,
            desc: RequestDesc::default(),
            tokens: None,
            attachment_index: 0,
            subtitle_index: parse_subtitle_track_index(rest)?,
        });
    }
    if let Some(rest) = match_name(&name, b"sub", b".sup") {
        return Ok(Route {
            proto,
            id,
            kind: Kind::SubtitlePgs,
            desc: RequestDesc::default(),
            tokens: None,
            attachment_index: 0,
            subtitle_index: parse_subtitle_track_index(rest)?,
        });
    }
    if let Some(rest) = name.strip_prefix(b"attachment-") {
        return Ok(Route {
            proto,
            id,
            kind: Kind::Attachment,
            desc: RequestDesc::default(),
            tokens: None,
            attachment_index: parse_decimal(rest)?,
            subtitle_index: 0,
        });
    }
    let (kind, rest, flags, desc) = select_descriptor(proto, &name)?;
    let tokens = tokenize(rest, flags, proto, kind)?;
    Ok(Route {
        proto,
        id,
        kind,
        desc,
        tokens: Some(tokens),
        attachment_index: 0,
        subtitle_index: 0,
    })
}

#[cfg(test)]
mod route_tests {
    use super::*;
    #[test]
    fn hls_and_dash_routes() {
        let r = parse_route("/hls/avc_aac.mp4/index-v1-a1.m3u8").unwrap();
        assert_eq!(r.kind, Kind::HlsIndex);
        assert_eq!(r.id, b"avc_aac.mp4");
        let t = r.tokens.unwrap();
        assert!(media::track_mask_is_bit_set(&t.tracks.masks[0], 0));
        assert!(media::track_mask_is_bit_set(&t.tracks.masks[1], 0));
        for (uri, kind, index) in [
            ("/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.m4s", Kind::HlsFmp4, 0),
            ("/hlsfmp4/avc_aac.mp4/seg-4-v1-a1.m4s", Kind::HlsFmp4, 3),
            (
                "/dash/avc_aac.mp4/fragment-3-i2-v1-x3.m4s",
                Kind::DashFragment,
                4,
            ),
        ] {
            let r = parse_route(uri).unwrap();
            assert_eq!(r.kind, kind);
            assert_eq!(r.tokens.unwrap().segment_index, index);
        }
        assert_eq!(
            parse_route("/dash/file/init-c1-v1-x3.mp4")
                .unwrap()
                .tokens
                .unwrap()
                .clip_index,
            0
        );
        for uri in [
            "/dash/file/fragment-1-f2-v1-x3.m4s",
            "/dash/file/fragment-1-s2-v1-x3.m4s",
            "/dash/file/fragment-3-f9-v1-x3.m4s",
            "/dash/file/init-s2-v1-x3.mp4",
            "/hls/file/seg-1-s2-v1-a1.ts",
            "/hls/file/index-s2-v1-a1.m3u8",
            "/hlsfmp4/file/seg-1-s2-v1-a1.m4s",
        ] {
            assert!(parse_route(uri).is_ok(), "{uri}");
        }
    }
    #[test]
    fn path_ids_and_attachment_routes() {
        for (uri, id) in [
            ("/hls/with%20space.mp4/master.m3u8", &b"with space.mp4"[..]),
            ("/hls/caf%C3%A9.mp4/master.m3u8", "café.mp4".as_bytes()),
            ("/hls/100%25.mp4/master.m3u8", b"100%.mp4"),
            ("/hls/a%2Fb/master.m3u8", b"a/b"),
        ] {
            assert_eq!(parse_route(uri).unwrap().id, id);
        }
        for proto in ["hls", "hlsfmp4", "dash"] {
            let r = parse_route(&format!("/{proto}/font.mkv/attachment-12")).unwrap();
            assert_eq!((r.kind, r.attachment_index), (Kind::Attachment, 12));
            let r = parse_route(&format!("/{proto}/font.mkv/sub-t2.ass")).unwrap();
            assert_eq!((r.kind, r.subtitle_index), (Kind::SubtitleAss, 2));
            let r = parse_route(&format!("/{proto}/font.mkv/sub-t3-head.ass")).unwrap();
            assert_eq!((r.kind, r.subtitle_index), (Kind::SubtitleAssHead, 3));
        }
        // A segment of ASS events selects its track as a WebVTT segment does.
        for proto in ["hls", "hlsfmp4"] {
            let r = parse_route(&format!("/{proto}/font.mkv/seg-4-t2.ass")).unwrap();
            let vtt = parse_route(&format!("/{proto}/font.mkv/seg-4-t2.vtt")).unwrap();
            assert_eq!(r.kind, Kind::HlsAss);
            assert_eq!(r.tokens, vtt.tokens);
            assert_eq!(r.desc, vtt.desc);
        }
    }
    #[test]
    fn malformed_routes() {
        for uri in [
            "/hlsfmp4/file/seg-0-v1-a1.m4s",
            "/hlsfmp4/file/seg-1-v1-a1.foo",
            "/hlsfmp4/file/masterx-v1.m3u8",
            "/hlsfmp4/file/index-v1-a1-zzz.m3u8",
            "/dash/file/fragment-1-f0-v1-x3.m4s",
            "/dash/file/fragment-1-f33-v1-x3.m4s",
        ] {
            assert_eq!(
                super::super::status_code(&parse_route(uri).unwrap_err()),
                400,
                "{uri}"
            );
        }
        for uri in [
            "",
            "/",
            "/hls",
            "/hls/file",
            "/hls/file/",
            "/hls//master.m3u8",
            "/hls/./master.m3u8",
            "/hls/%2e%2e/master.m3u8",
            "/hls/a%00b/master.m3u8",
            "/hls/file/master.m3u8/extra",
            "/HLS/file/master.m3u8",
            "/hls/%zz/master.m3u8",
            "/hls/file/attachment--1",
            "/hls/file/attachment-1.ttf",
        ] {
            assert_eq!(
                super::super::status_code(&parse_route(uri).unwrap_err()),
                404,
                "{uri}"
            );
        }
    }

    /// A file name that is not valid UTF-8 is still a Go string, so the ASCII
    /// grammar matches it and the tokenizer reaches the same branch. Each row
    /// is the exact status and body the supplied Go server answers (captured
    /// over raw sockets); the port used to refuse every such name with
    /// "unidentified request" before this byte-based parser.
    #[test]
    fn non_utf8_artifact_names_parse_like_go() {
        for (uri, status, message) in [
            (
                "/hls/avc_aac.mp4/%FF.m3u8",
                400,
                "unidentified m3u8 request \"\\xff.m3u8\"",
            ),
            (
                "/hls/avc_aac.mp4/attachment-%FF",
                404,
                "\"\\xff\" is not a number",
            ),
            (
                "/hls/avc_aac.mp4/sub-t%FF.ass",
                404,
                "\"\\xff\" is not a number",
            ),
            (
                "/dash/avc_aac.mp4/sub-t%FF.vtt",
                400,
                "did not consume the whole name \"-t\\xff\"",
            ),
            (
                "/hls/avc_aac.mp4/index-v%FF.m3u8",
                400,
                "did not consume the whole name \"-v\\xff\"",
            ),
            (
                "/dash/avc_aac.mp4/manifest%FF.mpd",
                400,
                "did not consume the whole name \"\\xff\"",
            ),
            (
                "/hls/avc_aac.mp4/seg-%FF-v1.m4s",
                400,
                "failed to parse segment index",
            ),
            (
                "/hls/avc_aac.mp4/index-x%FF.m3u8",
                400,
                "failed to parse version in \"-x\\xff\"",
            ),
            (
                "/hls/avc_aac.mp4/index-p%FF.m3u8",
                400,
                "unsupported token in \"-p\\xff\"",
            ),
            (
                "/hls/avc_aac.mp4/index-q%FF.m3u8",
                400,
                "failed to parse transcode spec in \"-q\\xff\": spec: token \"q\\xff\": codec letter ÿ is not supported",
            ),
            (
                "/hls/avc_aac.mp4/index-qaac%FFr100.m3u8",
                400,
                "failed to parse audio transcode spec in \"-qaac\\xffr100\": spec: audio token \"qaac\\xffr100\": channels: strconv.ParseUint: parsing \"\\xff\": invalid syntax",
            ),
        ] {
            let error = parse_route(uri).unwrap_err();
            assert_eq!(super::super::status_code(&error), status, "{uri}");
            assert_eq!(error.message(), message, "{uri}");
        }
        // A non-UTF-8 byte in the *ID* is still served as raw bytes.
        assert_eq!(
            parse_route("/hls/movie-%FF.mp4/master.m3u8").unwrap().id,
            b"movie-\xff.mp4"
        );
    }
}

#[cfg(test)]
mod transcode_route_tests {
    use super::*;
    #[test]
    fn audio_routes_and_refusals() {
        for (uri, kind, index) in [
            (
                "/hlsfmp4/9f3a/master-v1-a2-t1-qaac6r384.m3u8",
                Kind::HlsMaster,
                0,
            ),
            ("/hlsfmp4/9f3a/index-a2-qaac6r384.m3u8", Kind::HlsIndex, 0),
            ("/hlsfmp4/9f3a/seg-3-a2-qaac6r384.m4s", Kind::HlsFmp4, 2),
            ("/hlsfmp4/9f3a/init-a2-qaac6r384.mp4", Kind::HlsInit, 0),
        ] {
            let route = parse_route(uri).unwrap();
            assert_eq!(route.kind, kind);
            let t = route.tokens.unwrap();
            assert_eq!(t.segment_index, index);
            assert_eq!(
                t.audio_transcode.unwrap(),
                crate::transcode::spec::AudioSpec {
                    codec: "aac".into(),
                    channels: 6,
                    bitrate_bps: 384_000
                }
            );
            assert!(t.transcode.is_none());
        }
        let t = parse_route("/hlsfmp4/9f3a/master-v1-a2-qaac6r384.m3u8")
            .unwrap()
            .tokens
            .unwrap();
        assert!(media::track_mask_is_bit_set(&t.tracks.masks[0], 0));
        assert!(media::track_mask_is_bit_set(&t.tracks.masks[1], 1));
        for uri in [
            "/hlsfmp4/9f3a/master-v1-a2-qaac06r384.m3u8",
            "/hlsfmp4/9f3a/master-v1-a2-qaac7r384.m3u8",
            "/hlsfmp4/9f3a/master-v1-a2-qaxc6r384.m3u8",
            "/hlsfmp4/9f3a/master-v1-a2-qaac6r31.m3u8",
            "/hlsfmp4/9f3a/master-v1-a2-qaac6.m3u8",
            "/hlsfmp4/9f3a/master-qaac6r384-v1-a2.m3u8",
        ] {
            assert_eq!(
                super::super::status_code(&parse_route(uri).unwrap_err()),
                400,
                "{uri}"
            );
        }
        for uri in [
            "/hls/9f3a/master-v1-a2-qaac6r384.m3u8",
            "/hls/9f3a/seg-1-a2-qaac6r384.m4s",
            "/dash/9f3a/manifest-v1-a2-qaac6r384.mpd",
            "/hlsfmp4/9f3a/iframes-v1-qaac6r384.m3u8",
            "/hlsfmp4/9f3a/seg-1-a2-t1-qaac6r384.vtt",
        ] {
            let e = parse_route(uri).unwrap_err();
            assert_eq!(super::super::status_code(&e), 404, "{uri}");
            assert!(e.is(&crate::verr::ERR_UNSUPPORTED_FORMAT));
        }
    }
    #[test]
    fn video_routes_and_track_masks() {
        for (uri, kind, index, version) in [
            (
                "/hls/9f3a/master-v1-a2-qh720r3000.m3u8",
                Kind::HlsMaster,
                0,
                0,
            ),
            (
                "/hls/9f3a/index-v1-a2-qh720r3000.m3u8",
                Kind::HlsIndex,
                0,
                0,
            ),
            ("/hls/9f3a/seg-4-v1-a2-qh720r3000.ts", Kind::HlsTs, 3, 0),
            (
                "/hls/9f3a/seg-1-v1-a2-t3-qh720r3000.vtt",
                Kind::HlsVtt,
                0,
                0,
            ),
            (
                "/hls/9f3a/master-v1-a2-qh720r3000-x2.m3u8",
                Kind::HlsMaster,
                0,
                1,
            ),
            (
                "/hlsfmp4/9f3a/seg-3-v1-a2-qh720r3000.m4s",
                Kind::HlsFmp4,
                2,
                0,
            ),
            (
                "/hlsfmp4/9f3a/init-v1-a2-qh720r3000.mp4",
                Kind::HlsInit,
                0,
                0,
            ),
        ] {
            let r = parse_route(uri).unwrap();
            assert_eq!(r.kind, kind);
            let t = r.tokens.unwrap();
            assert_eq!((t.segment_index, t.version), (index, version));
            assert_eq!(
                t.transcode.unwrap(),
                crate::transcode::spec::Spec {
                    video_codec: "h264".into(),
                    max_height: 720,
                    max_bitrate_bps: 3_000_000,
                    burn_subtitle: 0
                }
            );
        }
        let t = parse_route("/hls/9f3a/master-v1-qh1080r0b1.m3u8")
            .unwrap()
            .tokens
            .unwrap();
        assert!(media::track_mask_is_bit_set(&t.tracks.masks[0], 0));
        assert_eq!(media::track_mask_get_set_bits(&t.tracks.masks[1]), 0);
        assert_eq!(media::track_mask_get_set_bits(&t.tracks.masks[2]), 0);
    }
}
