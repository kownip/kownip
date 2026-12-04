// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/queue/src/nzb.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! NZB parsing that accepts whatever SABnzbd accepts, with reposts merged.
//!
//! A part number listed twice in one file, or a file posted twice in one NZB (the same
//! name and part count), gives each segment alternate message-ids: copies of the same
//! article that a reader tries when a provider lacks the first. A copy whose size is far
//! from the first is a different article and is not merged.

use std::borrow::Cow;
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::LazyLock;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use regex::Regex;

/// Largest NZB we accept, raw or decompressed: 256 MB.
pub const MAX_NZB: u64 = 256_000_000;
/// Request body limit for uploads carrying one NZB, with room for multipart framing.
pub const MAX_UPLOAD: usize = 257_000_000;
/// Segments of this size or larger are dropped, like SABnzbd does.
const MAX_SEGMENT: u32 = 1 << 23;
/// Two listings of one part are copies of one article when their sizes differ by at
/// most this many parts per thousand: yEnc escaping and header lines vary by poster.
const SAME_SIZE_PERMILLE: u64 = 50;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("NZB is not valid XML: {0}")]
    Xml(#[from] quick_xml::Error),
    #[error("NZB contains no file with a valid segment")]
    Empty,
    #[error("NZB is larger than 256 MB")]
    TooLarge,
    #[error("NZB could not be decompressed: {0}")]
    Decompress(#[from] std::io::Error),
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Nzb {
    /// `<head><meta type="…">` pairs in document order; a type can repeat.
    pub meta: Vec<(String, String)>,
    pub files: Vec<File>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub subject: String,
    /// Posting time in Unix seconds, when the NZB carries a valid one.
    pub date: Option<i64>,
    /// Segments in part-number order; gaps are allowed.
    pub segments: Vec<Segment>,
    /// The part numbers skip some, so the NZB lacks those segments.
    pub gap: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Message-id without angle brackets.
    pub id: String,
    pub bytes: u32,
    /// Original NZB part number; repair checks it against decoded yEnc evidence.
    pub number: i64,
    /// Other message-ids posted for the same part, in NZB order.
    pub alternates: Vec<String>,
}

impl Segment {
    /// Whether `other` is a copy of this article: the same part with about its size.
    fn same_article(&self, other: &Self) -> bool {
        let (a, b) = (u64::from(self.bytes), u64::from(other.bytes));
        a.abs_diff(b) * 1000 <= a.max(b) * SAME_SIZE_PERMILLE
    }

    /// Adds `other` and its alternates as alternates, unless already known.
    fn absorb(&mut self, other: Self) {
        for id in std::iter::once(other.id).chain(other.alternates) {
            if id != self.id && !self.alternates.contains(&id) {
                self.alternates.push(id);
            }
        }
    }
}

impl Nzb {
    /// Values of every `<meta>` with this type.
    pub fn meta<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a str> {
        self.meta
            .iter()
            .filter(move |(k, _)| k == kind)
            .map(|(_, v)| v.as_str())
    }

    /// Hex SHA-256 over the primary message-ids, deduplicated and sorted, each length-prefixed so
    /// no two id sets hash the same input. Names and grouping do not count.
    pub fn content_hash(&self) -> String {
        use sha2::Digest as _;
        let ids: std::collections::BTreeSet<&str> = self
            .files
            .iter()
            .flat_map(|f| &f.segments)
            .map(|s| s.id.as_str())
            .collect();
        let mut hash = sha2::Sha256::new();
        for id in ids {
            hash.update((id.len() as u64).to_le_bytes());
            hash.update(id);
        }
        hash.finalize()
            .iter()
            .fold(String::with_capacity(64), |mut s, b| {
                use std::fmt::Write as _;
                let _ = write!(s, "{b:02x}");
                s
            })
    }
}

impl File {
    pub fn bytes(&self) -> u64 {
        self.segments.iter().map(|s| u64::from(s.bytes)).sum()
    }

    /// The filename named in the subject, or the whole subject.
    pub fn name(&self) -> &str {
        subject_name(&self.subject)
    }
}

/// Undoes gzip compression (detected by magic, like SABnzbd), capped at [`MAX_NZB`].
pub fn decompress(raw: &[u8]) -> Result<Cow<'_, [u8]>, Error> {
    if !raw.starts_with(&[0x1f, 0x8b]) {
        // ponytail: bzip2 NZBs are not handled; add a bz2 decoder here if indexers serve them.
        return if raw.len() as u64 > MAX_NZB {
            Err(Error::TooLarge)
        } else {
            Ok(Cow::Borrowed(raw))
        };
    }
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(raw)
        .take(MAX_NZB + 1)
        .read_to_end(&mut out)?;
    if out.len() as u64 > MAX_NZB {
        return Err(Error::TooLarge);
    }
    Ok(Cow::Owned(out))
}

/// Parses NZB XML.
///
/// Like SABnzbd: namespaces are ignored, segments with a missing or bad `number` or `bytes`
/// (or `bytes` outside `1..8 MiB`) are dropped, files without segments are dropped, and
/// only an NZB with no files left fails. Unlike SABnzbd, a repeated part number and a
/// file posted twice become alternates (see the module docs) instead of being dropped.
pub fn parse(xml: &[u8]) -> Result<Nzb, Error> {
    // ponytail: non-UTF-8 NZBs are read as Latin-1 instead of honouring the declared
    // encoding; enable quick-xml's `encoding` feature if other encodings show up.
    let xml = std::str::from_utf8(xml).map_or_else(
        |_| Cow::Owned(xml.iter().map(|&b| char::from(b)).collect()),
        Cow::Borrowed,
    );
    let mut reader = Reader::from_str(&xml);
    let mut nzb = Nzb::default();
    let mut file: Option<(File, BTreeMap<i64, Segment>)> = None;
    // Raw (still escaped) text of the open `<segment>` or `<meta>`.
    let mut text: Option<String> = None;
    let mut segment: Option<(Option<i64>, Option<u32>)> = None;
    let mut meta: Option<String> = None;
    loop {
        match reader.read_event()? {
            Event::Start(e) => match e.local_name().as_ref() {
                "file" => file = Some((file_start(&e)?, BTreeMap::new())),
                "segment" => {
                    let number = attr(&e, "number")?.and_then(|v| v.trim().parse().ok());
                    let bytes = attr(&e, "bytes")?
                        .and_then(|v| v.trim().parse::<u32>().ok())
                        .filter(|b| (1..MAX_SEGMENT).contains(b));
                    segment = Some((number, bytes));
                    text = Some(String::new());
                }
                "meta" => {
                    meta = attr(&e, "type")?.map(Cow::into_owned);
                    text = Some(String::new());
                }
                _ => {}
            },
            Event::Text(t) => {
                if let Some(s) = &mut text {
                    s.push_str(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some(s) = &mut text {
                    s.push_str(&quick_xml::escape::escape(t.xml10_content()));
                }
            }
            Event::GeneralRef(r) => {
                if let Some(s) = &mut text {
                    s.push('&');
                    s.push_str(&r.xml10_content());
                    s.push(';');
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                "segment" => {
                    let id = unescape(text.take().unwrap_or_default());
                    let id = id
                        .trim()
                        .trim_start_matches('<')
                        .trim_end_matches('>')
                        .trim();
                    if let (Some((Some(number), Some(bytes))), Some((_, segments))) =
                        (segment.take(), &mut file)
                    {
                        if !id.is_empty() {
                            let segment = Segment {
                                id: id.to_owned(),
                                bytes,
                                number,
                                alternates: Vec::new(),
                            };
                            match segments.entry(number) {
                                Entry::Vacant(slot) => {
                                    slot.insert(segment);
                                }
                                Entry::Occupied(mut first) => {
                                    if first.get().same_article(&segment) {
                                        first.get_mut().absorb(segment);
                                    }
                                }
                            }
                        }
                    }
                }
                "meta" => {
                    if let (Some(kind), Some(value)) = (meta.take(), text.take()) {
                        if !value.is_empty() {
                            nzb.meta.push((kind, unescape(value)));
                        }
                    }
                }
                "file" => {
                    if let Some((f, segments)) = file.take() {
                        add_file(&mut nzb.files, f, segments);
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    if nzb.files.is_empty() {
        return Err(Error::Empty);
    }
    Ok(nzb)
}

/// Adds a parsed file, or merges it into an earlier post of the same file.
fn add_file(files: &mut Vec<File>, mut file: File, mut segments: BTreeMap<i64, Segment>) {
    let Some(&last) = segments.keys().next_back() else {
        return;
    };
    let earlier = files.iter_mut().find(|earlier| {
        earlier.name() == file.name()
            && earlier.segments.last().map(|s| s.number) == Some(last)
            && earlier.segments.iter().all(|segment| {
                segments
                    .get(&segment.number)
                    .is_none_or(|other| segment.same_article(other))
            })
    });
    if let Some(earlier) = earlier {
        let mut merged: BTreeMap<i64, Segment> = std::mem::take(&mut earlier.segments)
            .into_iter()
            .map(|segment| (segment.number, segment))
            .collect();
        for (number, segment) in std::mem::take(&mut segments) {
            match merged.entry(number) {
                Entry::Vacant(slot) => {
                    slot.insert(segment);
                }
                Entry::Occupied(mut first) => first.get_mut().absorb(segment),
            }
        }
        earlier.date = match (earlier.date, file.date) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        earlier.gap = has_gap(&merged);
        earlier.segments = merged.into_values().collect();
        return;
    }
    file.gap = has_gap(&segments);
    file.segments = segments.into_values().collect();
    files.push(file);
}

/// The part numbers skip some, or do not start at 1.
fn has_gap(segments: &BTreeMap<i64, Segment>) -> bool {
    match (segments.keys().next(), segments.keys().next_back()) {
        (Some(&first), Some(&last)) => {
            first > 1
                || last
                    .checked_sub(first)
                    .is_none_or(|span| span >= i64::try_from(segments.len()).unwrap_or(i64::MAX))
        }
        _ => false,
    }
}

fn file_start(e: &BytesStart) -> Result<File, Error> {
    let subject = attr(e, "subject")?
        .filter(|s| !s.is_empty())
        .map_or_else(|| "unknown".to_owned(), Cow::into_owned);
    let date = attr(e, "date")?.and_then(|d| d.trim().parse().ok());
    Ok(File {
        subject,
        date,
        segments: Vec::new(),
        gap: false,
    })
}

fn attr<'a>(e: &'a BytesStart, name: &str) -> Result<Option<Cow<'a, str>>, Error> {
    for a in e.attributes() {
        let a = a.map_err(quick_xml::Error::from)?;
        if a.key.local_name().as_ref() == name {
            return Ok(Some(
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)?,
            ));
        }
    }
    Ok(None)
}

/// Resolves entity references; unknown ones are kept verbatim.
fn unescape(raw: String) -> String {
    match quick_xml::escape::unescape(&raw) {
        Ok(Cow::Owned(s)) => s,
        Ok(Cow::Borrowed(_)) | Err(_) => raw,
    }
}

/// SABnzbd's subject-to-filename rules: the last non-empty quoted string, else the last
/// filename-like token, else the whole subject.
fn subject_name(subject: &str) -> &str {
    static QUOTED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""([^"]*)""#).expect("valid regex literal"));
    static BASIC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b([\w\-+()' .,]+(?:\[[\w\-/+()' .,]*][\w\-+()' .,]*)*\.[A-Za-z0-9]{2,4})\b")
            .expect("valid regex literal")
    });
    let last = |re: &Regex, trim: &[char]| {
        re.captures_iter(subject)
            .filter_map(|c| c.get(1).map(|m| m.as_str().trim_matches(trim)))
            .filter(|n| !n.is_empty())
            .last()
    };
    last(&QUOTED, &[' ', '"'])
        .or_else(|| last(&BASIC, &[' ']))
        .unwrap_or(subject)
        .trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subject_names() {
        assert_eq!(
            subject_name(r#"[1/9] - "a.part01.rar" yEnc (1/50)"#),
            "a.part01.rar"
        );
        assert_eq!(subject_name("a.b.mkv yEnc (1/50)"), "a.b.mkv");
        assert_eq!(subject_name("0123abcdef"), "0123abcdef");
    }

    #[test]
    fn content_hash_ignores_order_and_repeats_but_not_boundaries() {
        let nzb = |files: &[&[&str]]| Nzb {
            meta: Vec::new(),
            files: files
                .iter()
                .map(|ids| File {
                    subject: "s".into(),
                    date: None,
                    gap: false,
                    segments: ids
                        .iter()
                        .enumerate()
                        .map(|(i, id)| Segment {
                            id: (*id).into(),
                            bytes: 1,
                            number: i64::try_from(i + 1).expect("small test NZB"),
                            alternates: Vec::new(),
                        })
                        .collect(),
                })
                .collect(),
        };
        let hash = nzb(&[&["a@b", "c@d"]]).content_hash();
        assert_eq!(nzb(&[&["c@d"], &["a@b", "c@d"]]).content_hash(), hash);
        assert_ne!(nzb(&[&["a@bc@d"]]).content_hash(), hash);
        assert_ne!(nzb(&[&["A@b", "c@d"]]).content_hash(), hash);
    }

    /// A file's subject and its `(number, bytes, id)` segments.
    type Listing<'a> = (&'a str, &'a [(i64, u32, &'a str)]);

    fn nzb(files: &[Listing<'_>]) -> Vec<u8> {
        let mut xml = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">"#,
        );
        for (subject, segments) in files {
            xml.push_str(&format!(
                r#"<file poster="p" date="1700000000" subject="{subject}"><groups><group>a.b</group></groups><segments>"#
            ));
            for (number, bytes, id) in *segments {
                xml.push_str(&format!(
                    r#"<segment bytes="{bytes}" number="{number}">{id}</segment>"#
                ));
            }
            xml.push_str("</segments></file>");
        }
        xml.push_str("</nzb>");
        xml.into_bytes()
    }

    #[test]
    fn a_repeated_part_number_becomes_an_alternate() {
        let parsed = parse(&nzb(&[(
            "&quot;a.mkv&quot; yEnc (1/2)",
            &[
                (1, 1000, "a@x"),
                (2, 1000, "b@x"),
                (1, 1010, "a2@x"),
                (2, 4000, "far@x"),
            ],
        )]))
        .unwrap();
        let file = &parsed.files[0];
        assert_eq!(file.name(), "a.mkv");
        assert_eq!(file.segments.len(), 2);
        assert_eq!(file.segments[0].alternates, ["a2@x"]);
        assert!(
            file.segments[1].alternates.is_empty(),
            "a part four times larger is another article"
        );
    }

    #[test]
    fn a_file_posted_twice_is_merged_and_fills_its_gaps() {
        let parsed = parse(&nzb(&[
            (
                "&quot;a.mkv&quot; yEnc (1/3)",
                &[(1, 1000, "a1@x"), (3, 500, "a3@x")],
            ),
            ("&quot;b.par2&quot; yEnc (1/1)", &[(1, 100, "p@x")]),
            (
                "repost &quot;a.mkv&quot; yEnc (1/3)",
                &[(1, 990, "b1@y"), (2, 1000, "b2@y"), (3, 505, "b3@y")],
            ),
        ]))
        .unwrap();
        assert_eq!(parsed.files.len(), 2);
        let file = &parsed.files[0];
        assert!(!file.gap);
        let ids: Vec<_> = file
            .segments
            .iter()
            .map(|s| (s.number, s.id.as_str(), s.alternates.clone()))
            .collect();
        assert_eq!(
            ids,
            [
                (1, "a1@x", vec!["b1@y".to_owned()]),
                (2, "b2@y", vec![]),
                (3, "a3@x", vec!["b3@y".to_owned()]),
            ]
        );
    }

    #[test]
    fn files_with_the_same_name_but_other_parts_stay_apart() {
        let parsed = parse(&nzb(&[
            (
                "&quot;a.mkv&quot; yEnc (1/2)",
                &[(1, 1000, "a1@x"), (2, 1000, "a2@x")],
            ),
            (
                "&quot;a.mkv&quot; yEnc (1/3)",
                &[(1, 1000, "b1@y"), (3, 1000, "b3@y")],
            ),
            (
                "&quot;a.mkv&quot; yEnc (1/2)",
                &[(1, 3000, "c1@z"), (2, 3000, "c2@z")],
            ),
        ]))
        .unwrap();
        assert_eq!(parsed.files.len(), 3);
        assert!(parsed
            .files
            .iter()
            .all(|f| f.segments.iter().all(|s| s.alternates.is_empty())));
    }

    #[test]
    fn parses_namespaces_meta_and_drops_bad_segments() {
        let xml = br#"<?xml version="1.0"?>
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
 <head><meta type="title">A &amp; B</meta><meta type="password">pw</meta></head>
 <file poster="p" date="1700000000" subject="x.bin">
  <segments>
   <segment bytes="10" number="2">&lt;two@x&gt;</segment>
   <segment bytes="0" number="3">zero@x</segment>
   <segment bytes="10" number="nope">bad@x</segment>
   <segment bytes="10" number="1"> one@x </segment>
  </segments>
 </file>
 <file subject="empty"><segments></segments></file>
</nzb>"#;
        let parsed = parse(xml).unwrap();
        assert_eq!(parsed.meta("title").collect::<Vec<_>>(), ["A & B"]);
        assert_eq!(parsed.meta("password").collect::<Vec<_>>(), ["pw"]);
        assert_eq!(parsed.files.len(), 1);
        let file = &parsed.files[0];
        assert_eq!(file.date, Some(1_700_000_000));
        let ids: Vec<_> = file.segments.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["one@x", "two@x"]);
        assert_eq!(file.bytes(), 20);
        assert!(matches!(parse(b"<nzb></nzb>"), Err(Error::Empty)));
    }

    #[test]
    fn gzip_is_undone_by_magic() {
        use std::io::Write as _;
        let xml = nzb(&[("x.bin", &[(1, 10, "a@x")])]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&xml).unwrap();
        let gz = gz.finish().unwrap();
        assert_eq!(decompress(&gz).unwrap().as_ref(), xml.as_slice());
        assert_eq!(decompress(&xml).unwrap().as_ref(), xml.as_slice());
    }
}
