//! The compact binary form of a [`Source`]: what a stored post list (`.layout` blob) holds.
//!
//! JSON repeats every field name and the article size for each of tens of thousands of
//! articles. Here a layout is its article count, the size most of its articles have, the
//! message-ids, and only the values that differ (other sizes, `begin` offsets,
//! alternates), each keyed by its article's index. Integers are LEB128.
//!
//! ```text
//! body    = version:u8 kind:u8 (plain | member)
//! plain   = layout
//! member  = volumes:n layout* member_json:bytes     (parts and crypt; small)
//! layout  = count:n usual:n id* sizes begins alts
//! id      = bytes
//! sizes   = n (gap:n size:n)*        gap = index - previous index - 1
//! begins  = n (gap:n begin:n)*
//! alts    = n (gap:n k:n id^k)*
//! bytes   = len:n byte^len
//! ```

use std::sync::Arc;

use super::Source;
use crate::archive::Member;
use crate::layout::{self, Layout, Segment};

/// The codec version this build writes and reads.
pub const VERSION: u8 = 1;

const KIND_PLAIN: u8 = 0;
const KIND_MEMBER: u8 = 1;

/// Why a compact source cannot be read.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CompactError {
    #[error("compact source version {0} is not supported (this build reads version {VERSION})")]
    Version(u8),
    #[error("unknown compact source kind {0}")]
    Kind(u8),
    #[error("compact source ends early")]
    Truncated,
    #[error("compact source has {0} bytes after its end")]
    Trailing(usize),
    #[error("compact source has a bad value: {0}")]
    Invalid(&'static str),
    #[error("compact source member: {0}")]
    Member(String),
    #[error("compact source layout: {0}")]
    Layout(#[from] layout::Error),
}

pub(super) fn encode(source: &Source) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + 48 * source.segments().count());
    out.push(VERSION);
    match source {
        Source::Plain { layout } => {
            out.push(KIND_PLAIN);
            put_layout(&mut out, layout);
        }
        Source::Member { volumes, member } => {
            out.push(KIND_MEMBER);
            put_n(&mut out, volumes.len() as u64);
            for layout in volumes {
                put_layout(&mut out, layout);
            }
            let json = serde_json::to_vec(member).expect("a Member always serializes");
            put_bytes(&mut out, &json);
        }
    }
    out
}

pub(super) fn decode(bytes: &[u8]) -> Result<Source, CompactError> {
    let mut r = Reader { bytes, at: 0 };
    let version = r.u8()?;
    if version != VERSION {
        return Err(CompactError::Version(version));
    }
    let source = match r.u8()? {
        KIND_PLAIN => Source::Plain {
            layout: Arc::new(get_layout(&mut r)?),
        },
        KIND_MEMBER => {
            let count = r.count()?;
            let mut volumes = Vec::with_capacity(count);
            for _ in 0..count {
                volumes.push(Arc::new(get_layout(&mut r)?));
            }
            let member: Member = serde_json::from_slice(r.bytes()?)
                .map_err(|e| CompactError::Member(e.to_string()))?;
            if member.parts.iter().any(|part| part.volume >= volumes.len()) {
                return Err(CompactError::Invalid("member part names a missing volume"));
            }
            Source::Member { volumes, member }
        }
        kind => return Err(CompactError::Kind(kind)),
    };
    match bytes.len() - r.at {
        0 => Ok(source),
        rest => Err(CompactError::Trailing(rest)),
    }
}

fn put_layout(out: &mut Vec<u8>, layout: &Layout) {
    let segments = layout.segments();
    let usual = usual_size(segments);
    put_n(out, segments.len() as u64);
    put_n(out, usual);
    for segment in segments {
        put_bytes(out, segment.message_id.as_bytes());
    }
    put_sparse(
        out,
        segments,
        |s| (s.size != usual).then_some(s.size),
        |out, size| {
            put_n(out, size);
        },
    );
    put_sparse(out, segments, |s| s.begin, put_n);
    put_sparse(
        out,
        segments,
        |s| (!s.alternates.is_empty()).then_some(&s.alternates),
        |out, alternates| {
            put_n(out, alternates.len() as u64);
            for id in alternates {
                put_bytes(out, id.as_bytes());
            }
        },
    );
}

fn get_layout(r: &mut Reader<'_>) -> Result<Layout, CompactError> {
    let count = r.count()?;
    let usual = r.n()?;
    let mut segments = Vec::with_capacity(count);
    for _ in 0..count {
        segments.push(Segment {
            message_id: r.string()?,
            size: usual,
            begin: None,
            alternates: Vec::new(),
        });
    }
    get_sparse(r, &mut segments, |r, segment| {
        segment.size = r.n()?;
        Ok(())
    })?;
    get_sparse(r, &mut segments, |r, segment| {
        segment.begin = Some(r.n()?);
        Ok(())
    })?;
    get_sparse(r, &mut segments, |r, segment| {
        let k = r.count()?;
        segment.alternates = (0..k).map(|_| r.string()).collect::<Result<_, _>>()?;
        Ok(())
    })?;
    Ok(Layout::new(segments)?)
}

/// The size most segments have (the smallest on a tie), 0 for none.
fn usual_size(segments: &[Segment]) -> u64 {
    let mut counts = std::collections::HashMap::new();
    for segment in segments {
        *counts.entry(segment.size).or_insert(0_usize) += 1;
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map_or(0, |(size, _)| size)
}

/// Writes the segments that have a value: their count, then each as the gap since the
/// previous one and the value.
fn put_sparse<'a, T>(
    out: &mut Vec<u8>,
    segments: &'a [Segment],
    value: impl Fn(&'a Segment) -> Option<T>,
    put: impl Fn(&mut Vec<u8>, T),
) {
    let found: Vec<(usize, T)> = segments
        .iter()
        .enumerate()
        .filter_map(|(i, s)| value(s).map(|v| (i, v)))
        .collect();
    put_n(out, found.len() as u64);
    let mut next = 0;
    for (index, v) in found {
        put_n(out, (index - next) as u64);
        put(out, v);
        next = index + 1;
    }
}

fn get_sparse(
    r: &mut Reader<'_>,
    segments: &mut [Segment],
    mut get: impl FnMut(&mut Reader<'_>, &mut Segment) -> Result<(), CompactError>,
) -> Result<(), CompactError> {
    let count = r.count()?;
    let mut next = 0_usize;
    for _ in 0..count {
        let index = usize::try_from(r.n()?)
            .ok()
            .and_then(|gap| next.checked_add(gap))
            .filter(|&index| index < segments.len())
            .ok_or(CompactError::Invalid("value for a missing article"))?;
        get(r, &mut segments[index])?;
        next = index + 1;
    }
    Ok(())
}

fn put_n(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put_n(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Result<u8, CompactError> {
        let byte = *self.bytes.get(self.at).ok_or(CompactError::Truncated)?;
        self.at += 1;
        Ok(byte)
    }

    fn n(&mut self) -> Result<u64, CompactError> {
        let mut n = 0_u64;
        for shift in (0..64).step_by(7) {
            let byte = self.u8()?;
            let bits = u64::from(byte & 0x7f);
            if shift == 63 && bits > 1 {
                return Err(CompactError::Invalid("integer overflows 64 bits"));
            }
            n |= bits << shift;
            if byte & 0x80 == 0 {
                return Ok(n);
            }
        }
        Err(CompactError::Invalid("integer overflows 64 bits"))
    }

    /// A count of items still to read: each takes at least one byte, so a count past the
    /// bytes left is corrupt (and never allocates).
    fn count(&mut self) -> Result<usize, CompactError> {
        usize::try_from(self.n()?)
            .ok()
            .filter(|&count| count <= self.bytes.len() - self.at)
            .ok_or(CompactError::Truncated)
    }

    fn bytes(&mut self) -> Result<&'a [u8], CompactError> {
        let len = self.count()?;
        let bytes = &self.bytes[self.at..self.at + len];
        self.at += len;
        Ok(bytes)
    }

    fn string(&mut self) -> Result<String, CompactError> {
        std::str::from_utf8(self.bytes()?)
            .map(str::to_owned)
            .map_err(|_| CompactError::Invalid("message-id is not UTF-8"))
    }
}
