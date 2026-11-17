//! Byte-exact port of Go's deflate/zlib compressor.
//!
//! The persisted MKV index blob is written by Go's `compress/zlib` at
//! `DefaultCompression` (level 6); `flate2`/miniz_oxide emit different, also
//! valid bytes. Byte-identical blobs therefore need Go's own encoder, which
//! this module ports from the Go standard library:
//!
//! - `compress/flate/token.go`       -> `token.rs`
//! - `compress/flate/huffman_code.go` -> `huffman.rs`
//! - `compress/flate/huffman_bit_writer.go` -> `bitwriter.rs`
//! - `compress/flate/deflate.go`     -> `compressor.rs`
//! - `compress/zlib/writer.go`       -> the zlib framing below
//! - `compress/flate/inflate.go` and `compress/zlib/reader.go` -> `inflate.rs`
//!
//! Only the writing paths a level-6 writer takes are ported. Go's `BestSpeed`
//! (`deflatefast.go`), `HuffmanOnly` and stored-only levels are not; asking for
//! them returns an error rather than silently producing different bytes.
//!
//! Reading: the persisted index blob still decodes through `flate2` (it reads
//! Go's streams and Go reads ours), whereas `mp4::uncompress_moov` uses
//! `inflate.rs` so malformed streams report Go's own zlib error strings and
//! byte offsets. `oracle_tests` checks the decoder against `zlib.NewReader`,
//! including mutated streams, and checks the encoder byte-for-byte.

mod bitwriter;
mod compressor;
mod huffman;
mod inflate;
mod token;

#[cfg(test)]
mod oracle_tests;
#[cfg(test)]
pub(crate) use oracle_tests::go_zlib_roundtrip;

pub(crate) use compressor::deflate_compress;
pub(crate) use inflate::{zlib_decompress_exact, ZlibError};

/// Go's `zlib.NewWriter` output for `DefaultCompression` (level 6): the two-byte
/// header, the deflate stream and the big-endian Adler-32 trailer.
pub(crate) fn zlib_compress(data: &[u8]) -> Vec<u8> {
    zlib_compress_level(data, -1).expect("default compression level is supported")
}

/// `zlib.NewWriterLevel` framing. The header FLEVEL bits and the Adler-32
/// trailer follow RFC 1950 exactly as Go writes them.
pub(crate) fn zlib_compress_level(data: &[u8], level: i32) -> Result<Vec<u8>, String> {
    let deflate = deflate_compress(data, level)?;
    let mut out = Vec::with_capacity(2 + deflate.len() + 4);
    // CMF: CINFO=7 (32 KiB window), CM=8 (deflate).
    out.push(0x78);
    // FLG: FLEVEL per level, FDICT=0, FCHECK making the pair a multiple of 31.
    let level = if level == -1 { 6 } else { level };
    let flevel: u8 = match level {
        -2 | 0 | 1 => 0,
        2..=5 => 1,
        6 => 2,
        7..=9 => 3,
        _ => unreachable!(),
    };
    let mut flg = flevel << 6;
    let header = ((0x78u16) << 8) | flg as u16;
    flg += (31 - header % 31) as u8;
    out.push(flg);
    out.extend_from_slice(&deflate);
    out.extend_from_slice(&adler32(data).to_be_bytes());
    Ok(out)
}

/// Go's `hash/adler32.Checksum`.
fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    // Process in blocks small enough that s2 cannot overflow u32.
    for chunk in data.chunks(5552) {
        for &b in chunk {
            s1 += b as u32;
            s2 += s1;
        }
        s1 %= MOD;
        s2 %= MOD;
    }
    (s2 << 16) | s1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adler32_matches_known_values() {
        assert_eq!(adler32(b""), 1);
        assert_eq!(adler32(b"a"), 0x0062_0062);
        assert_eq!(adler32(b"abc"), 0x024d_0127);
        // Regression against std::hash-like sliding checks: long inputs must
        // reduce modulo 65521.
        let long = vec![0xff; 100_000];
        assert_eq!(adler32(&long), 0x149a_302c);
    }

    #[test]
    fn zlib_round_trips_and_has_go_header() {
        let empty = zlib_compress(b"");
        assert_eq!(&empty[..2], &[0x78, 0x9c]);
        assert_eq!(&empty[empty.len() - 4..], &[0, 0, 0, 1]);
        let data = b"the quick brown fox jumps over the lazy dog";
        let z = zlib_compress(data);
        assert_eq!(&z[..2], &[0x78, 0x9c]);
        let mut d = flate2::read::ZlibDecoder::new(z.as_slice());
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut d, &mut out).unwrap();
        assert_eq!(out, data);
    }
}
