use crate::{
    error::{Error, Result},
    gofmt,
};
pub const BASE_OFFSET_MS: u32 = 10000;
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spec {
    pub video_codec: String,
    pub max_height: i64,
    pub max_bitrate_bps: u64,
    pub burn_subtitle: i64,
}
fn letter(c: &str) -> Option<char> {
    match c {
        "h264" => Some('h'),
        "hevc" => Some('x'),
        "av1" => Some('a'),
        _ => None,
    }
}
pub fn fmp4_only(codec: &str) -> bool {
    codec != "h264"
}
impl Spec {
    pub fn validate(&self) -> Result<()> {
        if letter(&self.video_codec).is_none() {
            return Err(Error::new(format!(
                "spec: video codec {}: want h264, hevc or av1",
                gofmt::quote(&self.video_codec)
            )));
        }
        if self.max_height != 0
            && (self.max_height % 2 != 0 || !(144..=4320).contains(&self.max_height))
        {
            return Err(Error::new(format!(
                "spec: max height {}: want 0 or an even value in [144, 4320]",
                self.max_height
            )));
        }
        if self.max_bitrate_bps != 0
            && (!self.max_bitrate_bps.is_multiple_of(1000)
                || !(100_000..=100_000_000).contains(&self.max_bitrate_bps))
        {
            return Err(Error::new(format!(
                "spec: max bitrate {}: want 0 or a multiple of 1000 in [100000, 100000000]",
                self.max_bitrate_bps
            )));
        }
        if self.burn_subtitle < 0 {
            return Err(Error::new(format!(
                "spec: burn subtitle {}: want 0 or a track number",
                self.burn_subtitle
            )));
        }
        Ok(())
    }
    pub fn token(&self) -> String {
        let mut s = format!(
            "q{}{}r{}",
            letter(&self.video_codec).unwrap_or('\0'),
            self.max_height,
            self.max_bitrate_bps / 1000
        );
        if self.burn_subtitle != 0 {
            s.push_str(&format!("b{}", self.burn_subtitle));
        }
        s
    }
}
/// Go's `parseCanonical` over a byte string: a token can carry bytes that are
/// not valid UTF-8 (a Go string can), and `strconv.ParseUint`'s error quotes
/// them with `%q`, so the number is read and reported as bytes.
fn canonical(s: &[u8], bits: u32) -> Result<u64> {
    if s.is_empty() {
        return Err(Error::new("empty number"));
    }
    if s.len() > 1 && s[0] == b'0' {
        return Err(Error::new(format!(
            "{} has a leading zero",
            gofmt::quote_bytes(s)
        )));
    }
    let bad = || {
        Error::new(format!(
            "strconv.ParseUint: parsing {}: invalid syntax",
            gofmt::quote_bytes(s)
        ))
    };
    if !s.iter().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let text = std::str::from_utf8(s).expect("digits are UTF-8");
    let n = text.parse::<u64>().map_err(|_| {
        Error::new(format!(
            "strconv.ParseUint: parsing {}: value out of range",
            gofmt::quote_bytes(s)
        ))
    })?;
    if bits < 64 && n >= (1u64 << bits) {
        return Err(Error::new(format!(
            "strconv.ParseUint: parsing {}: value out of range",
            gofmt::quote_bytes(s)
        )));
    }
    Ok(n)
}
fn cut(s: &[u8], sep: u8) -> Option<(&[u8], &[u8])> {
    s.iter()
        .position(|&b| b == sep)
        .map(|i| (&s[..i], &s[i + 1..]))
}
pub fn parse_token(tok: &str) -> Result<Spec> {
    parse_token_bytes(tok.as_bytes())
}
/// [`parse_token`] over the raw token bytes: Go's `ParseToken` takes a string,
/// which may hold bytes that are not valid UTF-8. Every message quotes the
/// token with `%q`, so its bytes are what must be matched.
pub fn parse_token_bytes(tok: &[u8]) -> Result<Spec> {
    let q = gofmt::quote_bytes(tok);
    if tok.len() < 2 || tok[0] != b'q' {
        return Err(Error::new(format!(
            "spec: token {q}: want q<c><H>r<K>[b<B>]"
        )));
    }
    let codec = match tok[1] {
        b'h' => "h264",
        b'x' => "hevc",
        b'a' => "av1",
        c => {
            return Err(Error::new(format!(
                "spec: token {q}: codec letter {} is not supported",
                c as char
            )))
        }
    };
    let rest = tok.get(2..).unwrap_or(b"");
    let (height, rest) =
        cut(rest, b'r').ok_or_else(|| Error::new(format!("spec: token {q}: missing r")))?;
    let height = canonical(height, 64)
        .map_err(|e| Error::wrap(format!("spec: token {q}: height: {e}"), &e))?
        as i64;
    let (bitrate, burn) = cut(rest, b'b').map_or((rest, None), |(k, b)| (k, Some(b)));
    let bitrate = canonical(bitrate, 32)
        .map_err(|e| Error::wrap(format!("spec: token {q}: bitrate: {e}"), &e))?
        * 1000;
    let burn = if let Some(b) = burn {
        let n = canonical(b, 64)
            .map_err(|e| Error::wrap(format!("spec: token {q}: burn subtitle: {e}"), &e))?;
        if n == 0 {
            return Err(Error::new(format!(
                "spec: token {q}: b0 is not canonical; omit b"
            )));
        }
        n as i64
    } else {
        0
    };
    let spec = Spec {
        video_codec: codec.into(),
        max_height: height,
        max_bitrate_bps: bitrate,
        burn_subtitle: burn,
    };
    spec.validate()
        .map_err(|e| Error::wrap(format!("spec: token {q}: {e}"), &e))?;
    Ok(spec)
}
pub fn output_size(src_w: i64, src_h: i64, max_h: i64) -> (i64, i64) {
    let h = if max_h > 0 && max_h < src_h {
        max_h
    } else {
        src_h
    };
    (2 * ((src_w * h + src_h) / (2 * src_h)), h)
}
pub fn level(h: i64) -> &'static str {
    if h <= 1088 {
        "4.1"
    } else {
        "5.1"
    }
}
pub fn codecs_attr(codec: &str, h: i64, audio: bool) -> String {
    let big = h > 1088;
    let name = match (codec, big) {
        ("hevc", false) => "hvc1.1.6.L123.B0",
        ("hevc", true) => "hvc1.1.6.L153.B0",
        ("av1", false) => "av01.0.08M.08",
        ("av1", true) => "av01.0.13M.08",
        (_, false) => "avc1.640029",
        (_, true) => "avc1.640033",
    };
    format!("{name}{}", if audio { ",mp4a.40.2" } else { "" })
}
pub fn default_bitrate(h: i64) -> u64 {
    if h <= 480 {
        1_500_000
    } else if h <= 720 {
        4_000_000
    } else if h <= 1080 {
        8_000_000
    } else {
        20_000_000
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioSpec {
    pub codec: String,
    pub channels: i64,
    pub bitrate_bps: u64,
}
fn audio_letter(codec: &str) -> Option<char> {
    match codec {
        "aac" => Some('a'),
        "eac3" => Some('e'),
        _ => None,
    }
}
impl AudioSpec {
    pub fn validate(&self) -> Result<()> {
        if audio_letter(&self.codec).is_none() {
            return Err(Error::new(format!(
                "spec: audio codec {}: want aac or eac3",
                gofmt::quote(&self.codec)
            )));
        }
        if !(1..=6).contains(&self.channels) {
            return Err(Error::new(format!(
                "spec: audio channels {}: want 1 to 6",
                self.channels
            )));
        }
        if !self.bitrate_bps.is_multiple_of(1000)
            || !(32_000..=1_024_000).contains(&self.bitrate_bps)
        {
            return Err(Error::new(format!(
                "spec: audio bitrate {}: want a multiple of 1000 in [32000, 1024000]",
                self.bitrate_bps
            )));
        }
        Ok(())
    }
    pub fn audio_token(&self) -> String {
        format!(
            "qa{}c{}r{}",
            audio_letter(&self.codec).unwrap_or('\0'),
            self.channels,
            self.bitrate_bps / 1000
        )
    }
}
pub fn parse_audio_token(tok: &str) -> Result<AudioSpec> {
    parse_audio_token_bytes(tok.as_bytes())
}
/// [`parse_audio_token`] over the raw token bytes (see [`parse_token_bytes`]).
pub fn parse_audio_token_bytes(tok: &[u8]) -> Result<AudioSpec> {
    let q = gofmt::quote_bytes(tok);
    if tok.len() < 3 || !tok.starts_with(b"qa") {
        return Err(Error::new(format!(
            "spec: audio token {q}: want qa<c>c<N>r<K>"
        )));
    }
    let codec = match tok[2] {
        b'a' => "aac",
        b'e' => "eac3",
        c => {
            return Err(Error::new(format!(
                "spec: audio token {q}: codec letter {} is not supported",
                c as char
            )))
        }
    };
    let rest = tok
        .get(3..)
        .and_then(|s| s.strip_prefix(b"c"))
        .ok_or_else(|| Error::new(format!("spec: audio token {q}: missing c")))?;
    let (channels, bitrate) = rest
        .iter()
        .position(|&b| b == b'r')
        .map(|i| (&rest[..i], &rest[i + 1..]))
        .ok_or_else(|| Error::new(format!("spec: audio token {q}: missing r")))?;
    let channels = canonical(channels, 64)
        .map_err(|e| Error::wrap(format!("spec: audio token {q}: channels: {e}"), &e))?
        as i64;
    let bitrate = canonical(bitrate, 32)
        .map_err(|e| Error::wrap(format!("spec: audio token {q}: bitrate: {e}"), &e))?
        * 1000;
    let spec = AudioSpec {
        codec: codec.into(),
        channels,
        bitrate_bps: bitrate,
    };
    spec.validate()
        .map_err(|e| Error::wrap(format!("spec: audio token {q}: {e}"), &e))?;
    Ok(spec)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_roundtrip_and_rejections() {
        for (codec, channels, bitrate, token) in [
            ("aac", 6, 384_000, "qaac6r384"),
            ("aac", 2, 160_000, "qaac2r160"),
            ("eac3", 6, 640_000, "qaec6r640"),
            ("aac", 1, 32_000, "qaac1r32"),
            ("eac3", 6, 1_024_000, "qaec6r1024"),
        ] {
            let s = AudioSpec {
                codec: codec.into(),
                channels,
                bitrate_bps: bitrate,
            };
            assert!(s.validate().is_ok());
            assert_eq!(s.audio_token(), token);
            assert_eq!(parse_audio_token(token).unwrap(), s);
        }
        for tok in [
            "",
            "qa",
            "qh720r3000",
            "qaac06r384",
            "qaac6r0384",
            "qaac0r384",
            "qaac7r384",
            "qaac6r31",
            "qaac6r1025",
            "qaxc6r384",
            "qaac6384",
            "qaa6r384",
            "qaac6r384b1",
            "qaac-6r384",
            "qaac6r3_84",
            "qaac6r99999999999",
        ] {
            assert!(parse_audio_token(tok).is_err(), "{tok}");
        }
    }
    #[test]
    fn video_tokens_and_geometry() {
        for tok in ["qh720r3000", "qh1080r0b1", "qx2160r8000", "qa0r0"] {
            let spec = parse_token(tok).unwrap();
            assert_eq!(spec.token(), tok);
        }
        for tok in [
            "",
            "qz720r3000",
            "qh0720r3000",
            "qh721r3000",
            "qh720r03000",
            "qh720r3000b0",
            "qh720r3000b-1",
        ] {
            assert!(parse_token(tok).is_err(), "{tok}");
        }
        assert_eq!(output_size(1920, 1080, 720), (1280, 720));
        assert_eq!(level(1088), "4.1");
        assert_eq!(level(1089), "5.1");
        assert_eq!(
            codecs_attr("hevc", 2160, true),
            "hvc1.1.6.L153.B0,mp4a.40.2"
        );
        assert_eq!(default_bitrate(720), 4_000_000);
    }
}

#[cfg(test)]
mod go_vector_tests {
    use super::*;
    #[test]
    fn token_rejections() {
        for tok in [
            "qh0720r1",
            "qh720r1b0",
            "qz720r1",
            "qh720",
            "qh-1r1",
            "qh720r1b",
            "qh99999999999999999999r1",
            "qh720r99999999999999999999",
            "qh720r2305843009213693952",
            "qh0720r3000",
            "qh720r03000",
            "qh720r3000b01",
            "qh00r0",
            "qh720r00",
            "qh720r01",
            "qh720r1b01",
            "qh720r1b99999999999999999999",
            "qh720r1r2",
            "qh720r-1",
            "qh721r1",
            "qh720r99999999",
            "qh720r50",
            "qhr1",
            "qh720rb1",
            "",
            "q",
            "x720r1",
        ] {
            assert!(parse_token(tok).is_err(), "{tok}");
        }
    }
    #[test]
    fn token_roundtrips() {
        for tok in [
            "qh720r3000",
            "qh1080r0b1",
            "qh0r0",
            "qh0r0b12",
            "qh480r1500b2",
            "qh2160r100000",
            "qh144r100",
            "qx720r3000",
            "qa1080r0b1",
        ] {
            let spec = parse_token(tok).unwrap();
            assert!(spec.validate().is_ok());
            assert_eq!(spec.token(), tok);
        }
    }
    #[test]
    fn dimensions_levels_and_bitrates() {
        for (w, h, cap, want) in [
            (1920, 1080, 720, (1280, 720)),
            (1440, 1080, 720, (960, 720)),
            (720, 480, 1080, (720, 480)),
            (1920, 1080, 0, (1920, 1080)),
            (1000, 1080, 720, (666, 720)),
            (1920, 1080, 480, (854, 480)),
        ] {
            assert_eq!(output_size(w, h, cap), want);
        }
        for (h, want) in [
            (480, "4.1"),
            (720, "4.1"),
            (1080, "4.1"),
            (1088, "4.1"),
            (1090, "5.1"),
            (2160, "5.1"),
        ] {
            assert_eq!(level(h), want);
        }
        for (h, want) in [
            (480, 1_500_000),
            (481, 4_000_000),
            (720, 4_000_000),
            (721, 8_000_000),
            (1080, 8_000_000),
            (1081, 20_000_000),
            (2160, 20_000_000),
        ] {
            assert_eq!(default_bitrate(h), want);
        }
        for (codec, h, want) in [
            ("hevc", 1080, "hvc1.1.6.L123.B0,mp4a.40.2"),
            ("hevc", 2160, "hvc1.1.6.L153.B0,mp4a.40.2"),
            ("av1", 1080, "av01.0.08M.08,mp4a.40.2"),
            ("av1", 2160, "av01.0.13M.08,mp4a.40.2"),
        ] {
            assert_eq!(codecs_attr(codec, h, true), want);
        }
        assert!(!fmp4_only("h264"));
        assert!(fmp4_only("hevc"));
        assert!(fmp4_only("av1"));
    }
}
