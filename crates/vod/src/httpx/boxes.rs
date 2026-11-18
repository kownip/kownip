//! ISO box scanning used by HTTP metadata and TS processing.

/// A complete box's type and payload within the input buffer.
pub struct BoxInfo<'a> {
    pub kind: [u8; 4],
    pub payload: &'a [u8],
}

pub fn walk_boxes(mut buf: &[u8]) -> Vec<BoxInfo<'_>> {
    let mut boxes = Vec::new();
    while buf.len() >= 8 {
        let mut size = u32::from_be_bytes(buf[..4].try_into().unwrap()) as u64;
        let kind = buf[4..8].try_into().unwrap();
        let mut header = 8;
        if size == 1 {
            if buf.len() < 16 {
                break;
            }
            size = u64::from_be_bytes(buf[8..16].try_into().unwrap());
            header = 16;
        } else if size == 0 {
            size = buf.len() as u64;
        }
        if size < header || size > buf.len() as u64 {
            break;
        }
        boxes.push(BoxInfo {
            kind,
            payload: &buf[header as usize..size as usize],
        });
        buf = &buf[size as usize..];
    }
    boxes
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn walks_extended_and_zero_size_boxes() {
        let bytes = [
            0, 0, 0, 1, b't', b'r', b'a', b'k', 0, 0, 0, 0, 0, 0, 0, 24, 0, 0, 0, 0, b's', b't',
            b's', b's',
        ];
        assert!(find_box(&bytes, b"stss", &[*b"trak"], 0));
        assert!(!find_box(&bytes, b"stss", &[], 0));
        assert!(walk_boxes(&bytes[..12]).is_empty());
    }
}
