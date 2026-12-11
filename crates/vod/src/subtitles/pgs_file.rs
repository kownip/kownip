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
    #[test]
    fn build_pgs_file_test() {
        let segments = [0x16, 0, 3, 7, 0x80, 4, 0x17, 0, 3, 1, 0, 2, 0x80, 0, 0];
        let result = records(&build_pgs_file(&[
            block(2500, &segments),
            block(5000, &[0x16, 0, 1, 7]),
        ]));
        assert_eq!(result.len(), 4);
        for (i, r) in result[..3].iter().enumerate() {
            assert_eq!((r.0, r.1, r.2), (225000, 0, [0x16, 0x17, 0x80][i]));
        }
        assert_eq!(result[0].3, [7, 0x80, 4]);
        assert_eq!(result[3].0, 450000);
    }
    #[test]
    fn drops_overrun_and_trailing_bytes() {
        assert_eq!(
            records(&build_pgs_file(&[block(
                1000,
                &[0x16, 0, 2, 1, 2, 0x14, 0, 16, 0xaa, 0xbb]
            )]))
            .len(),
            1
        );
        for tail in [&[0x16][..], &[0x16, 0][..]] {
            let mut data = vec![0x80, 0, 0];
            data.extend_from_slice(tail);
            assert_eq!(records(&build_pgs_file(&[block(0, &data)])).len(), 1);
        }
    }
    #[test]
    fn timing_and_empty() {
        for (ms, want) in [
            (0, 0),
            (1, 90),
            (1000, 90000),
            (2501, 225090),
            (-100, 0),
            (i64::MAX, u32::MAX),
        ] {
            let got = records(&build_pgs_file(&[block(ms, &[0x80, 0, 0])]));
            assert_eq!(got[0].0, want);
        }
        assert!(build_pgs_file(&[]).is_empty());
        assert!(build_pgs_file(&[block(1000, &[])]).is_empty());
    }
    #[test]
    fn fuzz_seed_records_are_complete() {
        for data in [
            &[0x16, 0, 1, 1, 0x80, 0, 0][..],
            &[0x16, 0, 8, 1][..],
            &[0x16, 0][..],
            &[][..],
        ] {
            records(&build_pgs_file(&[block(1000, data)]));
        }
    }
}
