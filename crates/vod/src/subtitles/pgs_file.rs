use super::Block;

pub fn build_pgs_file(blocks: &[Block]) -> Vec<u8> {
    let mut out = Vec::new();
    for block in blocks {
        let pts = if block.start_ms <= 0 {
            0
        } else if block.start_ms > u32::MAX as i64 / 90 {
            u32::MAX
        } else {
            (block.start_ms * 90) as u32
        };
        let mut data = block.data.as_slice();
        while data.len() >= 3 {
            let size = u16::from_be_bytes([data[1], data[2]]) as usize;
            if size + 3 > data.len() {
                break;
            }
            out.extend_from_slice(b"PG");
            out.extend_from_slice(&pts.to_be_bytes());
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&data[..size + 3]);
            data = &data[size + 3..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn block(start_ms: i64, data: &[u8]) -> Block {
        Block {
            start_ms,
            data: data.to_vec(),
            ..Default::default()
        }
    }
    fn records(data: &[u8]) -> Vec<(u32, u32, u8, Vec<u8>)> {
        let mut data = data;
        let mut out = Vec::new();
        while !data.is_empty() {
            assert!(data.len() >= 13);
            assert_eq!(&data[..2], b"PG");
            let pts = u32::from_be_bytes(data[2..6].try_into().unwrap());
            let dts = u32::from_be_bytes(data[6..10].try_into().unwrap());
            let size = u16::from_be_bytes(data[11..13].try_into().unwrap()) as usize;
            assert!(13 + size <= data.len());
            out.push((pts, dts, data[10], data[13..13 + size].to_vec()));
            data = &data[13 + size..];
        }
        out
    }
}
