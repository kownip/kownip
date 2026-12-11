//! ISO box scanning used by HTTP metadata and TS processing.

/// A complete box's type and payload within the input buffer.
pub struct BoxInfo<'a> {
    pub kind: [u8; 4],
    pub payload: &'a [u8],
}

/// The complete boxes at the start of `buf`.
pub fn walk_boxes(mut buf: &[u8]) -> impl Iterator<Item = BoxInfo<'_>> {
    std::iter::from_fn(move || {
        let mut size = u32::from_be_bytes(buf.get(..4)?.try_into().unwrap()) as u64;
        let kind = buf.get(4..8)?.try_into().unwrap();
        let mut header = 8;
        if size == 1 {
            size = u64::from_be_bytes(buf.get(8..16)?.try_into().unwrap());
            header = 16;
        } else if size == 0 {
            size = buf.len() as u64;
        }
        if size < header || size > buf.len() as u64 {
            return None;
        }
        let (this, rest) = buf.split_at(size as usize);
        buf = rest;
        Some(BoxInfo {
            kind,
            payload: &this[header as usize..],
        })
    })
}

pub fn find_box(buf: &[u8], wanted: &[u8; 4], containers: &[[u8; 4]], depth: usize) -> bool {
    if depth > 8 {
        return false;
    }
    for b in walk_boxes(buf) {
        if &b.kind == wanted {
            return true;
        }
        if containers.contains(&b.kind) && find_box(b.payload, wanted, containers, depth + 1) {
            return true;
        }
    }
    false
}
