//! Subtitle gaps: where the file's own subtitles show dialogue.
//!
//! Credits have no dialogue, so a dialogue cue inside a span the picture
//! calls credits (dark cards, a credits model's scores) says the span is a
//! dark scene, not credits. Extraction reads the cues of one text subtitle
//! track ([`pick_track`]) inside the windows it reads anyway (no extra
//! read), keeps the dialogue cues ([`is_dialogue`]) and stores them beside
//! the features. Files with no text track, or read before this, have no
//! cues: the check is skipped.
//!
//! Forced tracks are never used (they only cover foreign speech), and cues
//! that are only music or sound notes (`♪ ... ♪`, `[music]`) are not
//! dialogue: credits songs are often subtitled.

use serde_json::Value;

/// Subtitle formats ffmpeg turns into SRT.
const TEXT_FORMATS: [&str; 5] = ["srt", "subrip", "ass", "ssa", "webvtt"];

/// The subtitle track to read cues from, from a `media_info` JSON: the
/// 0-based ordinal among the file's subtitle tracks (ffmpeg's `s:N`) of the
/// first text track that is not forced, the default one first.
pub fn pick_track(media_info: &str) -> Option<usize> {
    let doc: Value = serde_json::from_str(media_info).ok()?;
    let tracks = doc.get("tracks")?.as_array()?;
    let subs: Vec<&Value> = tracks
        .iter()
        .filter(|t| t.get("type").and_then(Value::as_str) == Some("subtitle"))
        .collect();
    let usable = |t: &&Value| {
        let format = t
            .get("subtitle_format")
            .and_then(Value::as_str)
            .unwrap_or("");
        let forced = t.get("forced").and_then(Value::as_bool).unwrap_or(false);
        !forced && TEXT_FORMATS.contains(&format)
    };
    let default = |t: &&Value| t.get("default").and_then(Value::as_bool).unwrap_or(false);
    subs.iter()
        .position(|t| usable(t) && default(t))
        .or_else(|| subs.iter().position(usable))
}

/// Whether a cue's text is speech: not empty, and not only music or sound
/// notes (`♪`, `[...]`, `(...)`). Tags (`<i>`, `{\an8}`) are ignored.
pub fn is_dialogue(text: &str) -> bool {
    let mut plain = String::new();
    let mut skip: Option<char> = None;
    for c in text.chars() {
        match (skip, c) {
            (None, '<') => skip = Some('>'),
            (None, '{') => skip = Some('}'),
            (Some(end), c) if c == end => skip = None,
            (Some(_), _) => {}
            (None, c) => plain.push(c),
        }
    }
    plain.lines().any(|line| {
        let line = line.trim();
        if line.is_empty() || line.contains('♪') || line.contains('♫') || line.contains('#') {
            return false;
        }
        let noted = (line.starts_with('[') && line.ends_with(']'))
            || (line.starts_with('(') && line.ends_with(')'));
        !noted
    })
}

/// The dialogue cues of an SRT text as `(start_ms, end_ms)`, shifted by
/// `offset_ms` (the window start: ffmpeg writes window times).
pub fn parse_srt(text: &str, offset_ms: i64) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
        let Some(times) = lines.next() else { continue };
        let Some((a, b)) = times.split_once("-->") else {
            continue;
        };
        let (Some(start), Some(end)) = (srt_time(a), srt_time(b)) else {
            continue;
        };
        let body: Vec<&str> = lines.collect();
        if end > start && is_dialogue(&body.join("\n")) {
            out.push((start + offset_ms, end + offset_ms));
        }
    }
    out
}

/// `HH:MM:SS,mmm` (or `.mmm`) in ms.
fn srt_time(s: &str) -> Option<i64> {
    let s = s.split_whitespace().next()?;
    let (hms, ms) = s.split_once([',', '.'])?;
    let mut parts = hms.split(':').map(|p| p.parse::<i64>().ok());
    let (h, m, sec) = (parts.next()??, parts.next()??, parts.next()??);
    Some(((h * 60 + m) * 60 + sec) * 1000 + ms.parse::<i64>().ok()?)
}

/// How long dialogue cues cover inside `(start, end)`, ms.
pub fn dialogue_in(cues: &[(i64, i64)], start: i64, end: i64) -> i64 {
    cues.iter()
        .map(|&(a, b)| (b.min(end) - a.max(start)).max(0))
        .sum()
}

/// The stored form: magic, count, then start and end of each cue.
pub fn to_bytes(cues: &[(i64, i64)]) -> Vec<u8> {
    let mut out = b"MSS1".to_vec();
    out.extend_from_slice(&(cues.len() as u32).to_le_bytes());
    for (a, b) in cues {
        out.extend_from_slice(&a.to_le_bytes());
        out.extend_from_slice(&b.to_le_bytes());
    }
    out
}

/// Parses [`to_bytes`]; `None` when damaged.
pub fn from_bytes(b: &[u8]) -> Option<Vec<(i64, i64)>> {
    if b.get(..4)? != b"MSS1" {
        return None;
    }
    let n = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize;
    let body = b.get(8..)?;
    if body.len() != n.checked_mul(16)? {
        return None;
    }
    Some(
        body.as_chunks::<16>()
            .0
            .iter()
            .map(|c| {
                let (a, b) = c.split_at(8);
                (
                    i64::from_le_bytes(a.try_into().unwrap_or_default()),
                    i64::from_le_bytes(b.try_into().unwrap_or_default()),
                )
            })
            .collect(),
    )
}
