// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/stream/src/lib.rs (Layout) at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! Where each byte of a posted file lives: its articles in order, with exact decoded
//! sizes. Stored by moss as JSON; the `version` field guards the format.

use serde::{Deserialize, Serialize};

/// The stored format this build writes and reads.
pub const VERSION: u32 = 1;

/// One article of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    /// Without angle brackets. Empty for an article the NZB never listed: it reads as
    /// missing.
    pub message_id: String,
    /// Exact decoded size, from the article's yEnc part header.
    pub size: u64,
    /// `=ypart begin` offset in the posted file, when known: a provider serving another
    /// part then fails over instead of being played.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub begin: Option<u64>,
    /// Message-ids of the same article posted again, tried in order when no provider
    /// has an intact copy of `message_id`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternates: Vec<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("layout version {0} is not supported (this build reads version {VERSION})")]
    Version(u32),
    #[error("segment {0} is empty")]
    EmptySegment(usize),
    #[error("segment sizes overflow")]
    Overflow,
}

/// A file's segments in order, with the cumulative end offset of each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Stored", into = "Stored")]
pub struct Layout {
    segments: Vec<Segment>,
    ends: Vec<u64>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    segments: Vec<Segment>,
}

impl TryFrom<Stored> for Layout {
    type Error = Error;

    fn try_from(stored: Stored) -> Result<Self, Error> {
        if stored.version != VERSION {
            return Err(Error::Version(stored.version));
        }
        Self::new(stored.segments)
    }
}

impl From<Layout> for Stored {
    fn from(layout: Layout) -> Self {
        Self {
            version: VERSION,
            segments: layout.segments,
        }
    }
}

impl Layout {
    /// Fails on an empty segment or a total size past `u64::MAX`.
    pub fn new(segments: Vec<Segment>) -> Result<Self, Error> {
        let mut ends = Vec::with_capacity(segments.len());
        let mut end = 0_u64;
        for (index, segment) in segments.iter().enumerate() {
            if segment.size == 0 {
                return Err(Error::EmptySegment(index));
            }
            end = end.checked_add(segment.size).ok_or(Error::Overflow)?;
            ends.push(end);
        }
        Ok(Self { segments, ends })
    }

    /// File size in bytes.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.ends.last().copied().unwrap_or(0)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    #[must_use]
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// Offset of segment `index`'s first byte; [`len`](Self::len) for `index` past the
    /// last segment.
    #[must_use]
    pub fn start(&self, index: usize) -> u64 {
        match index.checked_sub(1) {
            None => 0,
            Some(prev) => self.ends.get(prev).copied().unwrap_or_else(|| self.len()),
        }
    }

    /// The segment holding `offset`; `None` at or past the end.
    #[must_use]
    pub fn locate(&self, offset: u64) -> Option<usize> {
        (offset < self.len()).then(|| self.ends.partition_point(|&end| end <= offset))
    }

    /// The segments of `layouts` end to end, as one file.
    pub fn concat<'a>(layouts: impl IntoIterator<Item = &'a Self>) -> Result<Self, Error> {
        Self::new(
            layouts
                .into_iter()
                .flat_map(|layout| layout.segments.iter().cloned())
                .collect(),
        )
    }
}
