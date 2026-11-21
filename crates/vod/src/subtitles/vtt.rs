use crate::{
    error::{Error, Result},
    media::{self, CodecId, MediaType},
};
pub const TIMESCALE: u32 = 1000;
pub const MIN_SEGMENT_SIZE: usize = 10;
pub const BASE_OFFSET_TICKS: u64 = 900000;
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cue {
    pub id: Vec<u8>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub tail: Vec<u8>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Doc {
    pub header: Vec<u8>,
    pub cues: Vec<Cue>,
    pub duration_ms: u64,
}
pub fn is_webvtt(data: &[u8]) -> bool {
    data.strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(data)
        .starts_with(b"WEBVTT")
}
pub fn read_timestamp(s: &[u8]) -> Option<(i64, usize)> {
    let mut i = 0;
    let sign = if s.first() == Some(&b'-') {
        i += 1;
        0i64
    } else {
        1
    };
    let start = i;
    let mut hours = 0i64;
    while i < s.len() && s[i].is_ascii_digit() {
        hours = hours.wrapping_mul(10).wrapping_add((s[i] - b'0') as i64);
        i += 1;
    }
    if i == start || s.get(i) != Some(&b':') {
        return None;
    }
    i += 1;
    if !s.get(i).is_some_and(u8::is_ascii_digit) || !s.get(i + 1).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let mut minutes = ((s[i] - b'0') * 10 + s[i + 1] - b'0') as i64;
    i += 2;
    let seconds;
    if s.get(i) == Some(&b':') {
        i += 1;
        if !s.get(i).is_some_and(u8::is_ascii_digit)
            || !s.get(i + 1).is_some_and(u8::is_ascii_digit)
        {
            return None;
        }
        seconds = ((s[i] - b'0') * 10 + s[i + 1] - b'0') as i64;
        i += 2;
    } else {
        seconds = minutes;
        minutes = hours;
        hours = 0;
    }
    let base =
        seconds.wrapping_add(60i64.wrapping_mul(minutes.wrapping_add(60i64.wrapping_mul(hours))));
    if !matches!(s.get(i), Some(b'.' | b',')) {
        return Some((sign.wrapping_mul(1000).wrapping_mul(base), i));
    }
    i += 1;
    if !s.get(i).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let mut ms = ((s[i] - b'0') as i64) * 100;
    i += 1;
    if s.get(i).is_some_and(u8::is_ascii_digit) {
        ms += ((s[i] - b'0') as i64) * 10;
        i += 1;
        if s.get(i).is_some_and(u8::is_ascii_digit) {
            ms += (s[i] - b'0') as i64;
            i += 1;
            while s.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
    }
    Some((
        sign.wrapping_mul(ms.wrapping_add(1000i64.wrapping_mul(base))),
        i,
    ))
}
pub fn format_timestamp(ms: i64) -> String {
    let ms = ms.max(0);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3600000,
        (ms / 60000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}
struct Line<'a> {
    start: usize,
    end: usize,
    text: &'a [u8],
}
fn lines(src: &[u8]) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut off = 0;
    loop {
        let next = src[off..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| off + i + 1);
        let end = next.unwrap_or(src.len());
        let mut text = &src[off..end];
        if text.ends_with(b"\n") {
            text = &text[..text.len() - 1];
        }
        if text.ends_with(b"\r") {
            text = &text[..text.len() - 1];
        }
        out.push(Line {
            start: off,
            end,
            text,
        });
        if let Some(n) = next {
            off = n;
        } else {
            break;
        }
    }
    out
}
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
pub fn parse(src: &[u8]) -> Result<Doc> {
    let lines = lines(src);
    let first = lines[0]
        .text
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(lines[0].text);
    if !first.starts_with(b"WEBVTT") {
        return Err(Error::new("subtitles: first line must be WEBVTT"));
    }
    let timing: Vec<_> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| find(l.text, b"-->").map(|m| (i, m)))
        .collect();
    if timing.is_empty() {
        return Ok(Doc {
            header: src.to_vec(),
            ..Default::default()
        });
    }
    let mut block = timing[0].0;
    if block > 0 && !lines[block - 1].text.is_empty() {
        block -= 1;
    }
    let mut doc = Doc {
        header: src[..lines[block].start].to_vec(),
        ..Default::default()
    };
    for (ti, mark) in timing {
        let text = lines[ti].text;
        let before = String::from_utf8_lossy(&text[..mark]);
        let Some((start, _)) = read_timestamp(before.trim().as_bytes()) else {
            continue;
        };
        let rest = &text[mark + 3..];
        let ws = rest
            .iter()
            .take_while(|&&b| b == b' ' || b == b'\t')
            .count();
        let Some((end, consumed)) = read_timestamp(&rest[ws..]) else {
            continue;
        };
        if start >= end {
            continue;
        }
        let id = if ti > 0 && !lines[ti - 1].text.is_empty() {
            lines[ti - 1].text.to_vec()
        } else {
            Vec::new()
        };
        let tail_start = lines[ti].start + mark + 3 + ws + consumed;
        let block_end = lines[ti + 1..]
            .iter()
            .find(|l| l.text.is_empty())
            .map_or(src.len(), |l| l.end);
        doc.cues.push(Cue {
            id,
            start_ms: start,
            end_ms: end,
            tail: src[tail_start..block_end].to_vec(),
        });
    }
    doc.duration_ms = doc
        .cues
        .iter()
        .rev()
        .take(10)
        .map(|c| c.end_ms.max(0) as u64)
        .max()
        .unwrap_or(0);
    Ok(doc)
}
pub fn segment_body(doc: &Doc, start: u64, end: u64) -> Vec<u8> {
    // The last segment's end is unbounded (u64::MAX): clamp before comparing as i64.
    let (start, end) = (
        start.min(i64::MAX as u64) as i64,
        end.min(i64::MAX as u64) as i64,
    );
    let mut out = doc.header.clone();
    for cue in &doc.cues {
        if !(cue.start_ms < end && cue.end_ms > start) {
            continue;
        }
        if !cue.id.is_empty() {
            out.extend_from_slice(&cue.id);
            out.push(b'\n');
        }
        out.extend_from_slice(format_timestamp(cue.start_ms).as_bytes());
        out.extend_from_slice(b" --> ");
        out.extend_from_slice(format_timestamp(cue.end_ms).as_bytes());
        out.extend_from_slice(&cue.tail);
    }
    if out.len() < MIN_SEGMENT_SIZE {
        out.resize(MIN_SEGMENT_SIZE, b'\n');
    }
    out
}
pub fn with_mpegts_offset(body: &[u8], ticks: u64) -> Vec<u8> {
    if ticks == 0 {
        return body.to_vec();
    }
    let line = format!("X-TIMESTAMP-MAP=MPEGTS:{ticks},LOCAL:00:00:00.000");
    let Some(nl) = body.iter().position(|&b| b == b'\n') else {
        let mut out = line.into_bytes();
        out.push(b'\n');
        out.extend_from_slice(body);
        return out;
    };
    let (head, rest) = body.split_at(nl + 1);
    let mut header_end = rest.len();
    let mut i = 0;
    while i < rest.len() {
        let Some(j) = rest[i..].iter().position(|&b| b == b'\n') else {
            break;
        };
        if j == 0 {
            header_end = i;
            break;
        }
        i += j + 1;
    }
    let (header, cues) = rest.split_at(header_end);
    let mut out = head.to_vec();
    if let Some(i) = find(header, b"X-TIMESTAMP-MAP=") {
        let start = header[..i]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |j| j + 1);
        let stop = header[i..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(header.len(), |j| i + j);
        out.extend_from_slice(&header[..start]);
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(&header[stop..]);
    } else {
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
        out.extend_from_slice(header);
    }
    out.extend_from_slice(cues);
    out
}
pub fn new_track(doc: &Doc, source_len: usize) -> media::Track {
    let full = doc.duration_ms.max(1);
    media::Track {
        media_info: media::MediaInfo {
            media_type: MediaType::Subtitle,
            timescale: TIMESCALE,
            frames_timescale: TIMESCALE,
            full_duration: full,
            duration: doc.duration_ms,
            duration_millis: doc.duration_ms as u32,
            bitrate: (source_len as u64)
                .wrapping_mul(1000)
                .wrapping_mul(8)
                .wrapping_div(full) as u32,
            codec_id: CodecId::WebVTT,
            tags: media::Tags {
                lang_str: "eng".into(),
                label: "English".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        total_frames_duration: doc.duration_ms,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamps() {
        for (s, want) in [
            ("00:00:00.000", Some((0, 12))),
            ("00:00:02.500", Some((2500, 12))),
            ("00:00:05.750", Some((5750, 12))),
            ("00:00:11.000", Some((11000, 12))),
            ("01:02:03.004", Some((3723004, 12))),
            ("03:25.500", Some((205500, 9))),
            ("00:00:01.5", Some((1500, 10))),
            ("00:00:01,25", Some((1250, 11))),
            ("00:00:01.2345", Some((1234, 13))),
            ("00:00:01", Some((1000, 8))),
            ("00:00", Some((0, 5))),
            ("0:00.000", Some((0, 8))),
            ("-00:00:01.000", Some((0, 13))),
            ("", None),
            ("abc", None),
            ("00", None),
            ("00:0", None),
        ] {
            assert_eq!(read_timestamp(s.as_bytes()), want, "{s}");
        }
        for (ms, s) in [
            (0, "00:00:00.000"),
            (2500, "00:00:02.500"),
            (5750, "00:00:05.750"),
            (11000, "00:00:11.000"),
            (3723004, "01:02:03.004"),
        ] {
            assert_eq!(format_timestamp(ms), s);
        }
    }
    #[test]
    fn corpus_segments_and_track() {
        let Some(root) = std::env::var_os("VOD_TEST_CORPUS") else {
            return;
        };
        let Ok(data) = std::fs::read(std::path::Path::new(&root).join("subs_en.vtt")) else {
            return;
        };
        assert!(is_webvtt(&data));
        let doc = parse(&data).unwrap();
        assert_eq!(doc.cues.len(), 3);
        assert_eq!(doc.duration_ms, 11000);
        assert_eq!(
            doc.header,
            b"WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000\n\n"
        );
        for (cue, (start, end)) in doc
            .cues
            .iter()
            .zip([(0, 2500), (3000, 5750), (9000, 11000)])
        {
            assert_eq!((cue.start_ms, cue.end_ms), (start, end));
            assert!(cue.id.is_empty());
        }
        let header = "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000\n\n";
        let first = "00:00:00.000 --> 00:00:02.500\nfirst subtitle line\n\n";
        let second =
            "00:00:03.000 --> 00:00:05.750\nsecond subtitle line\nspanning a segment boundary\n\n";
        let third = "00:00:09.000 --> 00:00:11.000\nthird subtitle line\n";
        for (start, end, want) in [
            (0, 4000, format!("{header}{first}{second}")),
            (4000, 8000, format!("{header}{second}")),
            (8000, 11000, format!("{header}{third}")),
        ] {
            assert_eq!(segment_body(&doc, start, end), want.as_bytes());
        }
        // The last segment has no end: its cues must still be there.
        assert_eq!(
            segment_body(&doc, 8000, u64::MAX),
            format!("{header}{third}").as_bytes()
        );
        let track = new_track(&doc, data.len());
        assert_eq!(track.media_info.media_type, MediaType::Subtitle);
        assert_eq!(track.media_info.timescale, 1000);
        assert_eq!(track.media_info.duration_millis, 11000);
        assert_eq!(track.media_info.tags.lang_str, "eng");
        assert_eq!(track.media_info.tags.label, "English");
        assert_eq!(
            track.media_info.bitrate,
            (data.len() as u64 * 8000 / 11000) as u32
        );
    }
    #[test]
    fn timestamp_map_only_changes_header() {
        let line = "X-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000";
        let body = b"WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000\n\n00:00:01.000 --> 00:00:02.000\nX-TIMESTAMP-MAP=old\n";
        assert_eq!(with_mpegts_offset(body, 0), body);
        assert_eq!(
            with_mpegts_offset(body, BASE_OFFSET_TICKS),
            format!("WEBVTT\n{line}\n\n00:00:01.000 --> 00:00:02.000\nX-TIMESTAMP-MAP=old\n")
                .as_bytes()
        );
        let embedded = b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nline\n";
        assert_eq!(
            with_mpegts_offset(embedded, BASE_OFFSET_TICKS),
            format!("WEBVTT\n{line}\n\n00:00:01.000 --> 00:00:02.000\nline\n").as_bytes()
        );
    }
}
