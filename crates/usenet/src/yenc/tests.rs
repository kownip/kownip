// Kernel agreement tests derived from usenet-rs (MIT), https://github.com/AugusDogus/usenet-rs src/yenc.rs at 88af673. See LICENSES/usenet-rs-MIT.txt.
use super::*;

/// splitmix64, so failures reproduce from the seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Feeds `src` in pieces of `split(at)` bytes, as a connection reads it, and returns the
/// output, the bytes consumed and how decoding ended.
fn feed(
    kernel: Kernel,
    src: &[u8],
    mut split: impl FnMut(usize) -> usize,
) -> (Vec<u8>, usize, DecodeEnd) {
    let mut out = Vec::new();
    let mut state = DecoderState::default();
    let mut pos = 0;
    while pos < src.len() {
        let piece = &src[pos..(pos + split(pos).max(1)).min(src.len())];
        out.reserve(piece.len());
        let (used, end) = simd::decode(kernel, piece, &mut out, &mut state);
        pos += used;
        if end != DecodeEnd::None {
            return (out, pos, end);
        }
    }
    (out, pos, DecodeEnd::None)
}

/// Decodes an article body (header lines first) the way the NNTP connection does: control
/// lines other than `=yend` are skipped, and the data ends at `=yend` or the terminator.
fn decode_article(kernel: Kernel, body: &[u8], mut split: impl FnMut(usize) -> usize) -> Vec<u8> {
    let mut pos = 0;
    for _ in 0..2 {
        pos += body[pos..].iter().position(|&b| b == b'\n').unwrap() + 1;
    }
    let mut out = Vec::new();
    loop {
        let (data, used, end) = feed(kernel, &body[pos..], &mut split);
        out.extend_from_slice(&data);
        pos += used;
        match end {
            DecodeEnd::Control => {
                let line_end = body[pos..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(body.len(), |n| pos + n + 1);
                let line = &body[pos..line_end];
                pos = line_end;
                if line.starts_with(b"end") || pos >= body.len() {
                    return out;
                }
            }
            DecodeEnd::Article | DecodeEnd::None => return out,
        }
    }
}

/// rapidyenc's own output, captured once through sabctools from articles that cover
/// canonical encodings, dot-stuffing, split escapes, bare line breaks and random bytes.
#[test]
fn matches_rapidyenc_golden_vectors() {
    let blob = include_bytes!("testdata/rapidyenc.bin");
    assert_eq!(&blob[..4], b"RYG1");
    let mut at = 4;
    let mut take = |n: usize| -> &'static [u8] {
        let slice = &blob[at..at + n];
        at += n;
        slice
    };
    let word = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap()) as usize;
    let count = word(take(4));
    let mut rng = Rng(7);
    for case in 0..count {
        let len = word(take(4));
        let body = take(len);
        let len = word(take(4));
        let expected = take(len);
        for kernel in Kernel::available() {
            assert_eq!(
                decode_article(kernel, body, |_| usize::MAX),
                expected,
                "case {case} on {kernel:?}"
            );
            assert_eq!(
                decode_article(kernel, body, |_| 1),
                expected,
                "case {case} on {kernel:?}, one byte at a time"
            );
            let mut pieces = Rng(rng.next());
            assert_eq!(
                decode_article(kernel, body, |_| 1 + pieces.below(200)),
                expected,
                "case {case} on {kernel:?}, random pieces"
            );
        }
    }
    assert_eq!(take(0).as_ptr(), blob[blob.len()..].as_ptr());
}
