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

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(id: &str, size: u64) -> Segment {
        Segment {
            message_id: id.to_owned(),
            size,
            begin: None,
            alternates: Vec::new(),
        }
    }

    #[test]
    fn locates_offsets_by_exact_sizes() {
        let layout = Layout::new(vec![segment("a", 10), segment("b", 5), segment("c", 7)]).unwrap();
        assert_eq!(layout.len(), 22);
        let found: Vec<_> = [0, 9, 10, 14, 15, 21, 22]
            .into_iter()
            .map(|offset| layout.locate(offset))
            .collect();
        assert_eq!(
            found,
            [Some(0), Some(0), Some(1), Some(1), Some(2), Some(2), None]
        );
        assert_eq!(
            (layout.start(0), layout.start(2), layout.start(3)),
            (0, 15, 22)
        );
        assert_eq!(Layout::new(Vec::new()).unwrap().locate(0), None);
    }

    #[test]
    fn rejects_empty_segments_and_overflow() {
        assert_eq!(
            Layout::new(vec![segment("a", 1), segment("b", 0)]),
            Err(Error::EmptySegment(1))
        );
        assert_eq!(
            Layout::new(vec![segment("a", u64::MAX), segment("b", 1)]),
            Err(Error::Overflow)
        );
    }

    #[test]
    fn round_trips_through_json_with_its_version() {
        let layout = Layout::new(vec![
            Segment {
                begin: Some(0),
                alternates: vec!["again@post".to_owned()],
                ..segment("first@post", 3)
            },
            segment("second@post", 4),
        ])
        .unwrap();
        let json = serde_json::to_value(&layout).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "version": 1,
                "segments": [
                    {"message_id": "first@post", "size": 3, "begin": 0, "alternates": ["again@post"]},
                    {"message_id": "second@post", "size": 4},
                ],
            })
        );
        let back: Layout = serde_json::from_value(json).unwrap();
        assert_eq!(back, layout);
        assert_eq!(back.locate(5), Some(1));
    }

    #[test]
    fn refuses_another_version_and_bad_sizes_when_read() {
        let other = serde_json::json!({"version": 2, "segments": []});
        let error = serde_json::from_value::<Layout>(other).unwrap_err();
        assert!(error.to_string().contains("version 2"), "{error}");
        let empty = serde_json::json!({"version": 1, "segments": [{"message_id": "a", "size": 0}]});
        assert!(serde_json::from_value::<Layout>(empty).is_err());
    }
}
