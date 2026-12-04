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

    fn special(&mut self) -> u8 {
        match self.below(24) {
            0..=2 => b'=',
            3..=4 => b'\r',
            5..=6 => b'\n',
            7 => b'.',
            8 => b'y',
            9 => 0,
            _ => self.next() as u8,
        }
    }
}

fn iterations(default: usize) -> usize {
    std::env::var("YENC_FUZZ_ITERS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(default)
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

fn assert_kernels_agree(src: &[u8], rng: &mut Rng) {
    let reference = feed(Kernel::Scalar, src, |_| usize::MAX);
    for kernel in Kernel::available() {
        let whole = feed(kernel, src, |_| usize::MAX);
        assert_eq!(
            whole, reference,
            "{kernel:?} differs from scalar on {src:?}"
        );
        let seed = rng.next();
        let mut pieces = Rng(seed);
        let split = feed(kernel, src, |_| 1 + pieces.below(150));
        assert_eq!(
            split, reference,
            "{kernel:?} split (seed {seed}) differs on {src:?}"
        );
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

/// Every article `yencoding` writes decodes to its data, with and without NNTP
/// dot-stuffing in place of escaped leading dots, and agrees with `yencoding`'s decoder.
#[test]
fn differential_fuzz_against_yencoding() {
    let mut rng = Rng(11);
    for _ in 0..iterations(1500) {
        let len = match rng.below(4) {
            0 => rng.below(70),
            1 => rng.below(700),
            _ => rng.below(9000),
        };
        let data: Vec<u8> = (0..len)
            .map(|_| match rng.below(6) {
                0 => [214, 224, 227, 19, 4, 0][rng.below(6)],
                _ => rng.next() as u8,
            })
            .collect();
        let line = 2 + rng.below(254) as u8;
        let size = data.len().max(1) as u64;
        let encoded = yencoding::encode_part(
            &data,
            &yencoding::EncodePartOptions {
                filename: "fuzz.bin",
                total_size: size,
                total_parts: 1,
                part: 1,
                begin: 1,
                end: size,
                whole_file_crc32: crc32(0, &data),
                line_length: line,
            },
        );
        let oracle = yencoding::decode(&encoded).expect("yencoding decodes its own output");
        assert_eq!(oracle.data, data);
        let mut body = encoded.clone();
        body.extend_from_slice(b".\r\n");
        let stuffed = dot_stuff(&encoded);
        let mut stuffed_body = stuffed;
        stuffed_body.extend_from_slice(b".\r\n");
        for kernel in Kernel::available() {
            let mut pieces = Rng(rng.next());
            assert_eq!(
                decode_article(kernel, &body, |_| 1 + pieces.below(3000)),
                data,
                "{kernel:?} line {line}"
            );
            assert_eq!(
                decode_article(kernel, &stuffed_body, |_| 1 + pieces.below(3000)),
                data,
                "{kernel:?} line {line}, dot-stuffed"
            );
        }
    }
}

/// Rewrites every escaped leading `.` (`=n`) as a dot-stuffed `..`, as a poster that
/// relies on NNTP dot-stuffing writes it.
fn dot_stuff(encoded: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(encoded.len());
    let mut line_start = true;
    let mut i = 0;
    while i < encoded.len() {
        if line_start && encoded[i] == b'=' && encoded.get(i + 1) == Some(&(b'.' + 64)) {
            out.extend_from_slice(b"..");
            i += 2;
            line_start = false;
            continue;
        }
        let b = encoded[i];
        out.push(b);
        line_start = b == b'\n';
        i += 1;
    }
    out
}

#[test]
fn kernels_agree_on_random_input() {
    let mut rng = Rng(1);
    for _ in 0..iterations(3000) {
        let len = rng.below(700);
        let src: Vec<u8> = (0..len).map(|_| rng.special()).collect();
        assert_kernels_agree(&src, &mut rng);
    }
}

#[test]
fn kernels_agree_on_every_escape_and_line_break_position() {
    const PATTERNS: &[&[u8]] = &[
        b"=",
        b"==",
        b"===",
        b"=\r",
        b"=\n",
        b"=\r\n",
        b"=y",
        b"\n=y",
        b"\r=y",
        b"\r\n=y",
        b"\r\n.=y",
        b"\n\r\r=y",
        b"=\n=y",
        b"=\r\n=y",
        b"\n==y",
        b"\r\n.",
        b"\r\n..",
        b"\r\n.\r\n",
        b"=\r\n.\r\n",
        b"\n.",
        b"\r\n",
        b"\n",
        b"\r",
        b"\n=",
        b"\n=\n",
    ];
    let mut rng = Rng(2);
    let base: Vec<u8> = (0..260).map(|_| (rng.next() as u8) | 0x80).collect();
    for pattern in PATTERNS {
        for at in 0..200 {
            let mut src = base.clone();
            src.splice(at..at, pattern.iter().copied());
            assert_kernels_agree(&src, &mut rng);
            assert_kernels_agree(&src[..at + pattern.len()], &mut rng);
        }
    }
}

#[test]
fn crc32_matches_check_value() {
    assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32(crc32(0, b"1234"), b"56789"), 0xCBF4_3926);
}

#[test]
fn incremental_decode_stops_at_control_and_terminator() {
    let data: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
    let encoded = yencoding::encode(&data, "x", 128);
    let start = encoded.iter().position(|&b| b == b'\n').unwrap() + 1;
    let yend = encoded.windows(7).position(|w| w == b"\r\n=yend").unwrap();
    let wire = [&encoded[start..yend], b"\r\n=yend\r\n".as_slice()].concat();
    for kernel in Kernel::available() {
        let (out, used, end) = feed(kernel, &wire, |_| 7);
        assert_eq!((end, &wire[used..]), (DecodeEnd::Control, &b"end\r\n"[..]));
        assert_eq!(out, data);
        let (_, used, end) = feed(kernel, b".\r\nrest", |_| usize::MAX);
        assert_eq!((used, end), (3, DecodeEnd::Article));
    }
}

#[test]
fn a_leading_dot_is_unstuffed_only_after_crlf() {
    for kernel in Kernel::available() {
        let (out, _, _) = feed(kernel, b"..*", |_| usize::MAX);
        assert_eq!(out, [b'.'.wrapping_sub(42), 0]);
        let (out, _, _) = feed(kernel, b"a\n.b", |_| usize::MAX);
        assert_eq!(out, b"a.b".map(|b| b.wrapping_sub(42)));
    }
}

#[test]
fn never_consumes_past_the_spare_capacity() {
    let src = vec![b'a'; 1000];
    for kernel in Kernel::available() {
        let mut out = Vec::with_capacity(300);
        out.extend_from_slice(&[1; 100]);
        let capacity = out.capacity();
        let spare = capacity - out.len();
        let (used, end) = simd::decode(kernel, &src, &mut out, &mut DecoderState::default());
        assert_eq!((used, end), (spare, DecodeEnd::None));
        assert_eq!(out.capacity(), capacity, "{kernel:?} reallocated");
        assert_eq!(out.len(), 100 + spare);
    }
}
