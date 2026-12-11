//! Test helper: rewrites a Matroska file with compressed tracks.
use super::*;
use crate::{ebml, media::Packing};
use std::{collections::HashMap, io::Write};

const ID_VOID: u32 = 0xEC;

pub(crate) fn zlib(data: &[u8]) -> Vec<u8> {
    let mut w = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
    w.write_all(data).unwrap();
    w.finish().unwrap()
}

/// The elements of `data`: ID, start of the element, payload.
fn elements(data: &[u8]) -> Vec<(u32, usize, &[u8])> {
    let mut c = ebml::Cursor::over(data);
    let mut out = Vec::new();
    while c.pos < c.end {
        let start = c.pos;
        let (id, _) = c.read_id().unwrap();
        let size = c.read_size(true).unwrap() as usize;
        out.push((id, start, &data[c.pos..c.pos + size]));
        c.pos += size;
    }
    out
}
/// An element with an 8-byte size, so its head does not depend on the payload.
pub(crate) fn element(id: u32, payload: &[u8]) -> Vec<u8> {
    let bytes = id.to_be_bytes();
    let at = bytes.iter().position(|b| *b != 0).unwrap();
    let mut out = bytes[at..].to_vec();
    out.extend((1u64 << 56 | payload.len() as u64).to_be_bytes());
    out.extend(payload);
    out
}
fn uint(payload: &[u8]) -> u64 {
    payload.iter().fold(0, |v, b| v << 8 | u64::from(*b))
}
pub(crate) fn uint_element(id: u32, value: u64) -> Vec<u8> {
    element(id, &value.to_be_bytes())
}

/// One compressed track.
pub(crate) struct PackedTrack {
    pub number: u64,
    pub packing: Packing,
    /// ContentEncodingScope: 1 for the frames, 2 for the CodecPrivate.
    pub scope: u64,
}
impl PackedTrack {
    pub fn zlib(number: u64) -> Self {
        Self {
            number,
            packing: Packing::Zlib,
            scope: 1,
        }
    }
    /// Strips `prefix`, which must start every frame of the track.
    pub fn strip(number: u64, prefix: &[u8]) -> Self {
        Self {
            number,
            packing: Packing::Strip(prefix.to_vec()),
            scope: 1,
        }
    }
    fn store(&self, data: &[u8]) -> Vec<u8> {
        match &self.packing {
            Packing::None => data.to_vec(),
            Packing::Strip(prefix) => data.strip_prefix(&prefix[..]).unwrap().into(),
            Packing::Zlib => zlib(data),
        }
    }
    fn encodings(&self) -> Vec<u8> {
        let compression = match &self.packing {
            Packing::None => return Vec::new(),
            Packing::Strip(prefix) => [
                uint_element(ID_CONTENT_COMP_ALGO, 3),
                element(ID_CONTENT_COMP_SETTINGS, prefix),
            ]
            .concat(),
            Packing::Zlib => uint_element(ID_CONTENT_COMP_ALGO, 0),
        };
        let encoding = [
            uint_element(ID_CONTENT_ENCODING_SCOPE, self.scope),
            uint_element(ID_CONTENT_ENCODING_TYPE, 0),
            element(ID_CONTENT_COMPRESSION, &compression),
        ]
        .concat();
        element(
            ID_CONTENT_ENCODINGS,
            &element(ID_CONTENT_ENCODING, &encoding),
        )
    }
}

/// How [`Repack::run`] changes a stored frame: track number, frame number in
/// that track, stored bytes.
type Edit<'a> = dyn Fn(u64, usize, Vec<u8>) -> Vec<u8> + 'a;

pub(crate) struct Repack<'a> {
    pub tracks: &'a [PackedTrack],
    pub cues: bool,
    /// Join up to four SimpleBlocks of this track that follow each other.
    pub lace: Option<u64>,
    pub edit: &'a Edit<'a>,
}

/// A block's track number and the rest: time (2 bytes), flags, frame.
fn split_block(block: &[u8]) -> (u64, &[u8]) {
    let mut c = ebml::Cursor::over(block);
    let (track, _) = c.read_num(8, true).unwrap();
    (track, &block[c.pos..])
}

impl Repack<'_> {
    pub fn run(&self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for (id, _, payload) in elements(data) {
            let payload = if id == ID_SEGMENT {
                self.segment(payload)
            } else {
                payload.to_vec()
            };
            out.extend(element(id, &payload));
        }
        out
    }

    fn segment(&self, segment: &[u8]) -> Vec<u8> {
        let seek_head = |positions: &[(u32, u64)]| {
            let entries = positions.iter().flat_map(|&(id, at)| {
                let entry = [
                    element(ID_SEEK_ID, &id.to_be_bytes()),
                    uint_element(ID_SEEK_POSITION, at),
                ];
                element(ID_SEEK_ENTRY, &entry.concat())
            });
            element(ID_SEEK_HEAD, &entries.collect::<Vec<_>>())
        };
        let mut sought = vec![ID_INFO, ID_TRACKS];
        if self.cues {
            sought.push(ID_CUES);
        }
        let blank: Vec<_> = sought.iter().map(|&id| (id, 0)).collect();
        let first = seek_head(&blank).len();
        let mut body = Vec::new();
        let mut positions = Vec::new();
        let mut counts = HashMap::new();
        // Old cluster position -> new one, and its blocks' old -> new positions.
        let mut clusters = HashMap::new();
        for (id, at, payload) in elements(segment) {
            let start = (first + body.len()) as u64;
            let new = match id {
                ID_SEEK_HEAD | ID_VOID => continue,
                ID_CUES if !self.cues => continue,
                ID_TRACKS => self.tracks_payload(payload),
                ID_CLUSTER => {
                    let (new, moved) = self.cluster(payload, &mut counts);
                    clusters.insert(at as u64, (start, moved));
                    new
                }
                ID_CUES => Self::cues_payload(payload, &clusters),
                _ => payload.to_vec(),
            };
            if sought.contains(&id) {
                positions.push((id, start));
            }
            body.extend(element(id, &new));
        }
        let mut out = seek_head(&positions);
        assert_eq!(out.len(), first);
        out.extend(body);
        out
    }

    fn pack(&self, number: u64) -> Option<&PackedTrack> {
        self.tracks.iter().find(|t| t.number == number)
    }

    fn tracks_payload(&self, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for (id, _, entry) in elements(payload) {
            // Not a CRC-32 of the old bytes.
            if id != ID_TRACK_ENTRY {
                continue;
            }
            let fields = elements(entry);
            let number = fields.iter().find(|f| f.0 == ID_TRACK_NUMBER);
            let pack = number.and_then(|f| self.pack(uint(f.2)));
            let mut new = Vec::new();
            for (id, _, field) in fields {
                let field = match pack {
                    Some(p) if id == ID_TRACK_CODEC_PRIVATE && p.scope & 2 != 0 => p.store(field),
                    _ => field.to_vec(),
                };
                new.extend(element(id, &field));
            }
            new.extend(pack.map_or(Vec::new(), PackedTrack::encodings));
            out.extend(element(id, &new));
        }
        out
    }

    fn store(&self, block: &[u8], counts: &mut HashMap<u64, usize>) -> Vec<u8> {
        let (track, rest) = split_block(block);
        assert_eq!(rest[2] & 6, 0, "the input has no lacing");
        let n = counts.entry(track).or_default();
        let stored = self
            .pack(track)
            .filter(|p| p.scope & 1 != 0)
            .map_or_else(|| rest[3..].to_vec(), |p| p.store(&rest[3..]));
        *n += 1;
        (self.edit)(track, *n - 1, stored)
    }

    fn cluster(
        &self,
        payload: &[u8],
        counts: &mut HashMap<u64, usize>,
    ) -> (Vec<u8>, HashMap<u64, u64>) {
        let children = elements(payload);
        let mut out = Vec::new();
        let mut moved = HashMap::new();
        let mut at = 0;
        while at < children.len() {
            let (id, start, child) = children[at];
            at += 1;
            moved.insert(start as u64, out.len() as u64);
            let new = match id {
                ID_SIMPLE_BLOCK => {
                    let track = split_block(child).0;
                    let mut laces = vec![self.store(child, counts)];
                    while self.lace == Some(track) && laces.len() < 4 {
                        match children.get(at) {
                            Some(&(ID_SIMPLE_BLOCK, _, next)) if split_block(next).0 == track => {
                                laces.push(self.store(next, counts));
                                at += 1;
                            }
                            _ => break,
                        }
                    }
                    block(child, &laces)
                }
                ID_BLOCK_GROUP => elements(child)
                    .into_iter()
                    .flat_map(|(id, _, field)| match id {
                        ID_BLOCK => element(id, &block(field, &[self.store(field, counts)])),
                        _ => element(id, field),
                    })
                    .collect(),
                // A CRC-32 no longer fits; nothing reads PrevSize or Position.
                0xBF | 0xAB | 0xA7 => continue,
                _ => child.to_vec(),
            };
            out.extend(element(id, &new));
        }
        (out, moved)
    }

    fn cues_payload(payload: &[u8], clusters: &HashMap<u64, (u64, HashMap<u64, u64>)>) -> Vec<u8> {
        let mut out = Vec::new();
        for (id, _, point) in elements(payload) {
            if id != ID_CUE_POINT {
                continue;
            }
            let mut new = Vec::new();
            for (id, _, field) in elements(point) {
                if id != ID_CUE_TRACK_POSITIONS {
                    new.extend(element(id, field));
                    continue;
                }
                let row = elements(field);
                let cluster = row.iter().find(|f| f.0 == ID_CUE_CLUSTER_POSITION).unwrap();
                let (cluster, moved) = &clusters[&uint(cluster.2)];
                let row = row.into_iter().flat_map(|(id, _, value)| match id {
                    ID_CUE_CLUSTER_POSITION => uint_element(id, *cluster),
                    ID_CUE_RELATIVE_POSITION => uint_element(id, moved[&uint(value)]),
                    _ => element(id, value),
                });
                new.extend(element(id, &row.collect::<Vec<_>>()));
            }
            out.extend(element(id, &new));
        }
        out
    }
}

/// `old` with `laces` as its frames, Xiph-laced when there are several.
fn block(old: &[u8], laces: &[Vec<u8>]) -> Vec<u8> {
    let (_, rest) = split_block(old);
    let mut out = old[..old.len() - rest.len() + 3].to_vec();
    if laces.len() > 1 {
        *out.last_mut().unwrap() |= 2;
        out.push(laces.len() as u8 - 1);
        for lace in &laces[..laces.len() - 1] {
            out.extend(std::iter::repeat_n(0xff, lace.len() / 255));
            out.push((lace.len() % 255) as u8);
        }
    }
    out.extend(laces.concat());
    out
}
