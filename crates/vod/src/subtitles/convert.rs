use super::{ass_file::normalized, Block, Cue, Doc};
use std::collections::HashSet;
pub const DOC_HEADER: &[u8] = b"WEBVTT\n\n";
fn trim<'a>(mut s: &'a [u8], chars: &[u8]) -> &'a [u8] {
    while s.first().is_some_and(|b| chars.contains(b)) {
        s = &s[1..];
    }
    while s.last().is_some_and(|b| chars.contains(b)) {
        s = &s[..s.len() - 1];
    }
    s
}
fn whitespace(s: &[u8]) -> bool {
    String::from_utf8_lossy(s).trim().is_empty()
}
fn next_start(blocks: &[Block], i: usize) -> i64 {
    blocks.get(i + 1).map_or(0, |b| b.start_ms)
}
fn cue_end(start: i64, duration: i64, next: i64) -> i64 {
    if duration > 0 {
        start + duration
    } else if next > start {
        next
    } else {
        start + 2000
    }
}
fn push(cues: &mut Vec<Cue>, start: i64, end: i64, settings: bool, payload: &[u8]) {
    if end <= start || payload.is_empty() {
        return;
    }
    let mut tail = if settings {
        b" line:10%\n".to_vec()
    } else {
        vec![b'\n']
    };
    tail.extend_from_slice(payload);
    tail.extend_from_slice(b"\n\n");
    cues.push(Cue {
        start_ms: start,
        end_ms: end,
        tail,
        ..Default::default()
    });
}
fn build_doc(cues: Vec<Cue>) -> Doc {
    let duration_ms = cues
        .iter()
        .map(|c| c.end_ms.max(0) as u64)
        .max()
        .unwrap_or(0);
    Doc {
        header: DOC_HEADER.to_vec(),
        cues,
        duration_ms,
    }
}
fn escaped(out: &mut Vec<u8>, b: u8) {
    match b {
        b'&' => out.extend_from_slice(b"&amp;"),
        b'<' => out.extend_from_slice(b"&lt;"),
        b'>' => out.extend_from_slice(b"&gt;"),
        _ => out.push(b),
    }
}
fn contains(s: &[u8], sub: &[u8]) -> bool {
    s.windows(sub.len()).any(|w| w == sub)
}
fn srt_text(raw: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut settings = false;
    let mut i = 0;
    // The last of each closing byte: no search starts after it.
    let last = |byte| raw.iter().rposition(|&b| b == byte);
    let (last_brace, last_angle) = (last(b'}'), last(b'>'));
    let close = |i: usize, byte, last: Option<usize>| {
        last.filter(|&last| last > i)
            .and_then(|_| raw[i..].iter().position(|&b| b == byte))
    };
    while i < raw.len() {
        match raw[i] {
            b'{' => {
                if let Some(j) = close(i, b'}', last_brace) {
                    if contains(&raw[i + 1..i + j], b"\\an8") {
                        settings = true;
                    }
                    i += j + 1;
                } else {
                    out.push(b'{');
                    i += 1;
                }
            }
            b'<' => {
                if let Some(j) = close(i, b'>', last_angle) {
                    let tag = String::from_utf8_lossy(&raw[i + 1..i + j]);
                    let name = tag.split_whitespace().next().unwrap_or("").to_lowercase();
                    if matches!(name.as_str(), "i" | "/i" | "b" | "/b" | "u" | "/u") {
                        out.extend_from_slice(&raw[i..=i + j]);
                    }
                    i += j + 1;
                } else {
                    out.extend_from_slice(b"&lt;");
                    i += 1;
                }
            }
            b => {
                escaped(&mut out, b);
                i += 1;
            }
        }
    }
    (out, settings)
}
fn ass_text(raw: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut settings = false;
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'{' => {
                let Some(j) = raw[i..].iter().position(|&b| b == b'}') else {
                    break;
                };
                for tag in raw[i + 1..i + j].split(|&b| b == b'\\').skip(1) {
                    let lower = String::from_utf8_lossy(tag).trim().to_lowercase();
                    match lower.as_str() {
                        "i" | "i1" => out.extend_from_slice(b"<i>"),
                        "i0" => out.extend_from_slice(b"</i>"),
                        "b" | "b1" => out.extend_from_slice(b"<b>"),
                        "b0" => out.extend_from_slice(b"</b>"),
                        "u" | "u1" => out.extend_from_slice(b"<u>"),
                        "u0" => out.extend_from_slice(b"</u>"),
                        "an8" => settings = true,
                        _ => {}
                    }
                }
                i += j + 1;
            }
            b'\\' if i + 1 < raw.len() && matches!(raw[i + 1], b'N' | b'n' | b'h') => {
                if raw[i + 1] == b'h' {
                    out.extend_from_slice("\u{a0}".as_bytes());
                } else {
                    out.push(b'\n');
                }
                i += 2;
            }
            b => {
                escaped(&mut out, b);
                i += 1;
            }
        }
    }
    (out, settings)
}
pub fn from_srt_blocks(blocks: &[Block]) -> Doc {
    let mut cues = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        let (payload, settings) = srt_text(&normalized(&b.data));
        push(
            &mut cues,
            b.start_ms,
            cue_end(b.start_ms, b.duration_ms, next_start(blocks, i)),
            settings,
            trim(&payload, b" \t\n"),
        );
    }
    build_doc(cues)
}
pub fn from_webvtt_blocks(blocks: &[Block]) -> Doc {
    let mut cues = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        let data = normalized(&b.data);
        let mut payload = data.as_slice();
        if let Some(rest) = payload.strip_prefix(b"WEBVTT") {
            if rest.is_empty() || matches!(rest[0], b'\n' | b' ' | b'\t') {
                payload = rest.iter().position(|&b| b == b'\n').map_or(&[][..], |n| {
                    let mut r = &rest[n + 1..];
                    while r.first() == Some(&b'\n') {
                        r = &r[1..];
                    }
                    r
                });
            }
        }
        payload = trim(payload, b"\n");
        if whitespace(payload) {
            continue;
        }
        push(
            &mut cues,
            b.start_ms,
            cue_end(b.start_ms, b.duration_ms, next_start(blocks, i)),
            false,
            payload,
        );
    }
    build_doc(cues)
}
pub fn from_mov_text_blocks(blocks: &[Block]) -> Doc {
    let mut cues = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        if b.data.len() < 2 {
            continue;
        }
        let n = u16::from_be_bytes([b.data[0], b.data[1]]) as usize;
        if n == 0 || n > b.data.len() - 2 {
            continue;
        }
        let mut payload = Vec::new();
        for byte in normalized(&b.data[2..n + 2]) {
            escaped(&mut payload, byte);
        }
        push(
            &mut cues,
            b.start_ms,
            cue_end(b.start_ms, b.duration_ms, next_start(blocks, i)),
            false,
            trim(&payload, b" \t\n"),
        );
    }
    build_doc(cues)
}
struct Event {
    start: i64,
    duration: i64,
    order: i64,
    text: Vec<u8>,
}
/// The events of one track. A block has one line; a file can put 16 MB of
/// shortest lines in it.
pub(crate) const MAX_EVENTS: usize = 10 * super::MAX_CUES;

pub fn from_ass_blocks(blocks: &[Block]) -> Doc {
    let mut events = Vec::new();
    for b in blocks {
        let data = normalized(&b.data);
        for mut line in data.split(|&c| c == b'\n') {
            if line.starts_with(b"Comment:") {
                continue;
            }
            if let Some(rest) = line.strip_prefix(b"Dialogue:") {
                line = rest;
                while matches!(line.first(), Some(b' ' | b'\t')) {
                    line = &line[1..];
                }
            }
            let fields: Vec<_> = line.splitn(9, |&c| c == b',').collect();
            if fields.len() != 9 || whitespace(fields[8]) {
                continue;
            }
            if events.len() == MAX_EVENTS {
                break;
            }
            let order = std::str::from_utf8(fields[0])
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            events.push(Event {
                start: b.start_ms,
                duration: b.duration_ms,
                order,
                text: fields[8].to_vec(),
            });
        }
    }
    events.sort_by_key(|e| (e.start, e.order));
    let mut seen = HashSet::new();
    let mut cues = Vec::new();
    for (i, event) in events.iter().enumerate() {
        if event.order != 0 && !seen.insert(event.order) {
            continue;
        }
        let (payload, settings) = ass_text(&event.text);
        let next = events.get(i + 1).map_or(0, |e| e.start);
        push(
            &mut cues,
            event.start,
            cue_end(event.start, event.duration, next),
            settings,
            trim(&payload, b" \t\n"),
        );
    }
    build_doc(cues)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn block(start_ms: i64, duration_ms: i64, data: &[u8]) -> Block {
        Block {
            start_ms,
            duration_ms,
            data: data.to_vec(),
        }
    }
    #[test]
    fn a_block_of_many_ass_lines() {
        let data = b"0,,,,,,,,a\n".repeat(MAX_EVENTS + 10);
        let doc = from_ass_blocks(&[block(0, 1000, &data)]);
        assert_eq!(doc.cues.len(), MAX_EVENTS);
    }
    #[test]
    fn srt_conversion() {
        let doc = from_srt_blocks(&[block(
            500,
            1500,
            br#"Hello <i>world</i> & <b>x</b> <font color="red">red</font> <u>u</u> tail<"#,
        )]);
        assert_eq!(
            doc.cues[0].tail,
            b"\nHello <i>world</i> &amp; <b>x</b> red <u>u</u> tail&lt;\n\n"
        );
        assert_eq!(
            (doc.cues[0].start_ms, doc.cues[0].end_ms, doc.duration_ms),
            (500, 2000, 2000)
        );
        assert_eq!(doc.header, DOC_HEADER);
        let doc = from_srt_blocks(&[block(0, 1000, b"\xef\xbb\xbf{\\an8}Line1\r\nLine2\r\n")]);
        assert_eq!(doc.cues[0].tail, b" line:10%\nLine1\nLine2\n\n");
        assert!(from_srt_blocks(&[block(0, 1000, b" \r\n\t ")])
            .cues
            .is_empty());
        let doc = from_srt_blocks(&[block(0, 0, b"a"), block(1500, 0, b"b")]);
        assert_eq!((doc.cues[0].end_ms, doc.cues[1].end_ms), (1500, 3500));
    }
    /// 4 MB of open tags: a search from each to the end is 8e12 steps.
    #[test]
    fn open_tags_take_one_pass() {
        let text = b"{<".repeat(2 << 20);
        let start = std::time::Instant::now();
        let doc = from_srt_blocks(&[block(0, 1000, &text)]);
        assert_eq!(doc.cues[0].tail.len(), 1 + 5 * (2 << 20) + 2);
        assert!(start.elapsed().as_secs() < 20);
    }
    #[test]
    fn ass_conversion() {
        let doc = from_ass_blocks(&[block(
            500,
            1500,
            br"0,0,Default,,0,0,0,,{\i1}Italic{\i0} and {\b1}bold{\b0}\Nnew line\hand & <tag>",
        )]);
        assert_eq!(
            doc.cues[0].tail,
            "\n<i>Italic</i> and <b>bold</b>\nnew line\u{a0}and &amp; &lt;tag&gt;\n\n".as_bytes()
        );
        let doc = from_ass_blocks(&[block(600, 1400, br"1,0,Default,,0,0,0,,{\an8}Top\htext")]);
        assert_eq!(doc.cues[0].tail, " line:10%\nTop\u{a0}text\n\n".as_bytes());
        let doc = from_ass_blocks(&[
            block(2000, 1000, b"2,0,Default,,0,0,0,,second"),
            block(0, 1000, b"3,0,Default,,0,0,0,,third"),
            block(0, 1000, b"3,0,Default,,0,0,0,,duplicate"),
        ]);
        assert_eq!(doc.cues.len(), 2);
        assert_eq!(doc.cues[0].tail, b"\nthird\n\n");
        assert_eq!(doc.cues[1].tail, b"\nsecond\n\n");
        let doc = from_ass_blocks(&[
            block(0, 1000, b"Comment: 0,0,Default,,0,0,0,,hidden"),
            block(0, 1000, b"bad,line"),
            block(0, 1000, b"4,Marked=0,Default,,0,0,0,,SSA text"),
            block(500, 1000, b"not an event at all"),
        ]);
        assert_eq!(doc.cues.len(), 1);
        assert_eq!(doc.cues[0].tail, b"\nSSA text\n\n");
        let doc = from_ass_blocks(&[
            block(0, 0, b"1,0,Default,,0,0,0,,a"),
            block(1200, 0, b"2,0,Default,,0,0,0,,b"),
        ]);
        assert_eq!((doc.cues[0].end_ms, doc.cues[1].end_ms), (1200, 3200));
    }
    #[test]
    fn vtt_and_mov_text_conversion() {
        let doc = from_webvtt_blocks(&[block(600, 1500, b"WebVTT cue one")]);
        assert_eq!(doc.cues[0].tail, b"\nWebVTT cue one\n\n");
        assert_eq!(doc.duration_ms, 2100);
        let doc = from_webvtt_blocks(&[block(
            0,
            1000,
            b"\xef\xbb\xbfWEBVTT\r\n\r\nline1\r\nline2\r\n",
        )]);
        assert_eq!(doc.cues[0].tail, b"\nline1\nline2\n\n");
        assert!(from_webvtt_blocks(&[block(0, 1000, b" \r\n")])
            .cues
            .is_empty());
        let sample = |text: &[u8]| {
            let mut sample = (text.len() as u16).to_be_bytes().to_vec();
            sample.extend_from_slice(text);
            sample
        };
        let mut data = sample(b"Hello & welcome");
        data.extend_from_slice(b"\0\0\0\x16styl\0\x01");
        let doc = from_mov_text_blocks(&[block(500, 1500, &data)]);
        assert_eq!(doc.cues[0].tail, b"\nHello &amp; welcome\n\n");
        assert_eq!(doc.duration_ms, 2000);
        let doc = from_mov_text_blocks(&[block(0, 1000, &sample(b"a\r\n<b> & c"))]);
        assert_eq!(doc.cues[0].tail, b"\na\n&lt;b&gt; &amp; c\n\n");
        let doc = from_mov_text_blocks(&[
            block(0, 1000, b""),
            block(1000, 1000, b"\0"),
            block(2000, 1000, b"\0\xc8abc"),
            block(3000, 1000, b"\0\0"),
        ]);
        assert!(doc.cues.is_empty());
        assert_eq!(doc.duration_ms, 0);
        let doc =
            from_mov_text_blocks(&[block(0, 0, &sample(b"a")), block(1200, 0, &sample(b"b"))]);
        assert_eq!((doc.cues[0].end_ms, doc.cues[1].end_ms), (1200, 3200));
    }
    #[test]
    fn converted_docs_serve() {
        let doc = from_srt_blocks(&[block(500, 1500, b"one & two"), block(2500, 1500, b"three")]);
        let want = b"WEBVTT\n\n00:00:00.500 --> 00:00:02.000\none &amp; two\n\n00:00:02.500 --> 00:00:04.000\nthree\n\n";
        assert_eq!(super::super::segment_body(&doc, 0, 4000), want);
        assert_eq!(super::super::segment_body(&doc, 1000, 4000), want);
    }
}
