//! One-shot Go-compatible DEFLATE/zlib decoder, ported from Go's
//! `compress/flate/inflate.go` and `compress/zlib/reader.go`.
//!
//! It exists for the *diagnostics*: MP4 `uncompress_moov` reports Go's zlib
//! errors verbatim (`flate: corrupt input before offset N`, `unexpected EOF`,
//! `zlib: invalid checksum`, ...), and flate2's backend has its own text and no
//! offsets. Data decoding stays on flate2 elsewhere, so this decoder is checked
//! against Go on mutated streams in `oracle_tests.rs`.
//!
//! The port mirrors Go's bit reader and Huffman tables exactly, including the
//! `readHuffman` minimum-code-length optimisation that keeps errors (and their
//! offsets) at the same byte as Go.

const MAX_CODE_LEN: usize = 16;
const MAX_NUM_LIT: usize = 286;
const MAX_NUM_DIST: usize = 30;
const NUM_CODES: usize = 19;
const MAX_MATCH_OFFSET: usize = 32768;

const HUFFMAN_CHUNK_BITS: u32 = 9;
const HUFFMAN_NUM_CHUNKS: usize = 1 << HUFFMAN_CHUNK_BITS;
const HUFFMAN_COUNT_MASK: u32 = 15;
const HUFFMAN_VALUE_SHIFT: u32 = 4;

const CODE_ORDER: [usize; NUM_CODES] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// A zlib failure split the way Go's caller sees it: `zlib.NewReader` failures
/// ("... zlib open failed: ...") versus `io.ReadFull` failures
/// ("... uncompress failed: ...").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ZlibError {
    /// `zlib.NewReader` returned this error.
    Open(String),
    /// Reading the requested bytes returned this error.
    Read(String),
}

impl ZlibError {
    pub(crate) fn message(&self) -> &str {
        match self {
            ZlibError::Open(m) | ZlibError::Read(m) => m,
        }
    }
}

struct HuffmanDecoder {
    min: u32,
    chunks: [u32; HUFFMAN_NUM_CHUNKS],
    links: Vec<Vec<u32>>,
    link_mask: u32,
}

impl HuffmanDecoder {
    fn new() -> Self {
        Self {
            min: 0,
            chunks: [0; HUFFMAN_NUM_CHUNKS],
            links: Vec::new(),
            link_mask: 0,
        }
    }

    /// `huffmanDecoder.init` in Go. Returns false for an oversubscribed or
    /// under-subscribed (non-degenerate) tree.
    fn init(&mut self, lengths: &[u8]) -> bool {
        if self.min != 0 {
            *self = HuffmanDecoder::new();
        }
        let mut count = [0i32; MAX_CODE_LEN];
        let mut min = 0usize;
        let mut max = 0usize;
        for &n in lengths {
            let n = n as usize;
            if n == 0 {
                continue;
            }
            if min == 0 || n < min {
                min = n;
            }
            if n > max {
                max = n;
            }
            count[n] += 1;
        }
        // Empty tree: the symbol decoder fails later if it is used.
        if max == 0 {
            return true;
        }

        let mut code = 0i32;
        let mut nextcode = [0i32; MAX_CODE_LEN];
        for i in min..=max {
            code <<= 1;
            nextcode[i] = code;
            code += count[i];
        }
        // Complete tree, except the zlib-compatible degenerate single code.
        if code != 1i32 << max && !(code == 1 && max == 1) {
            return false;
        }

        self.min = min as u32;
        if max as u32 > HUFFMAN_CHUNK_BITS {
            let num_links = 1usize << (max as u32 - HUFFMAN_CHUNK_BITS);
            self.link_mask = (num_links - 1) as u32;

            let link = (nextcode[HUFFMAN_CHUNK_BITS as usize + 1] >> 1) as usize;
            self.links = vec![Vec::new(); HUFFMAN_NUM_CHUNKS - link];
            for j in link..HUFFMAN_NUM_CHUNKS {
                let reverse = ((j as u16).reverse_bits() >> (16 - HUFFMAN_CHUNK_BITS)) as usize;
                let off = j - link;
                self.chunks[reverse] =
                    ((off as u32) << HUFFMAN_VALUE_SHIFT) | (HUFFMAN_CHUNK_BITS + 1);
                self.links[off] = vec![0; num_links];
            }
        }

        for (i, &n) in lengths.iter().enumerate() {
            let n = n as usize;
            if n == 0 {
                continue;
            }
            let code = nextcode[n];
            nextcode[n] += 1;
            let chunk = ((i as u32) << HUFFMAN_VALUE_SHIFT) | n as u32;
            let reverse = ((code as u16).reverse_bits() >> (16 - n)) as usize;
            if n as u32 <= HUFFMAN_CHUNK_BITS {
                let mut off = reverse;
                while off < HUFFMAN_NUM_CHUNKS {
                    self.chunks[off] = chunk;
                    off += 1 << n;
                }
            } else {
                let j = reverse & (HUFFMAN_NUM_CHUNKS - 1);
                let value = (self.chunks[j] >> HUFFMAN_VALUE_SHIFT) as usize;
                let linktab = &mut self.links[value];
                let rev = reverse >> HUFFMAN_CHUNK_BITS;
                let mut off = rev;
                while off < linktab.len() {
                    linktab[off] = chunk;
                    off += 1 << (n - HUFFMAN_CHUNK_BITS as usize);
                }
            }
        }
        true
    }
}

fn fixed_huffman_decoder() -> HuffmanDecoder {
    let mut bits = [0u8; 288];
    for (i, b) in bits.iter_mut().enumerate() {
        *b = if i < 144 {
            8
        } else if i < 256 {
            9
        } else if i < 280 {
            7
        } else {
            8
        };
    }
    let mut h = HuffmanDecoder::new();
    h.init(&bits);
    h
}

struct InputStream<'a> {
    data: &'a [u8],
    pos: usize,
}

impl InputStream<'_> {
    fn read_byte(&mut self) -> Option<u8> {
        let b = self.data.get(self.pos).copied()?;
        self.pos += 1;
        Some(b)
    }
}

struct BitReader<'a> {
    src: InputStream<'a>,
    b: u32,
    nb: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            src: InputStream { data, pos: 0 },
            b: 0,
            nb: 0,
        }
    }

    fn more_bits(&mut self) -> Result<(), String> {
        let c = self
            .src
            .read_byte()
            .ok_or_else(|| "unexpected EOF".to_string())?;
        self.b |= (c as u32) << self.nb;
        self.nb += 8;
        Ok(())
    }

    fn corrupt(&self) -> String {
        format!("flate: corrupt input before offset {}", self.src.pos)
    }

    /// `huffmanDecoder.huffSym` in Go.
    fn huff_sym(&mut self, h: &HuffmanDecoder) -> Result<u32, String> {
        let mut n = h.min;
        let mut nb = self.nb;
        let mut b = self.b;
        loop {
            while nb < n {
                let c = match self.src.read_byte() {
                    Some(c) => c,
                    None => {
                        self.b = b;
                        self.nb = nb;
                        return Err("unexpected EOF".to_string());
                    }
                };
                b |= (c as u32) << (nb & 31);
                nb += 8;
            }
            let mut chunk = h.chunks[(b & (HUFFMAN_NUM_CHUNKS as u32 - 1)) as usize];
            n = chunk & HUFFMAN_COUNT_MASK;
            if n > HUFFMAN_CHUNK_BITS {
                chunk = h.links[(chunk >> HUFFMAN_VALUE_SHIFT) as usize]
                    [(b >> HUFFMAN_CHUNK_BITS) as usize & h.link_mask as usize];
                n = chunk & HUFFMAN_COUNT_MASK;
            }
            if n <= nb {
                if n == 0 {
                    self.b = b;
                    self.nb = nb;
                    return Err(self.corrupt());
                }
                self.b = b >> (n & 31);
                self.nb = nb - n;
                return Ok(chunk >> HUFFMAN_VALUE_SHIFT);
            }
        }
    }

    /// Take `n` low bits.
    fn take_bits(&mut self, n: u32) -> u32 {
        let v = self.b & ((1u32 << n) - 1);
        self.b >>= n;
        self.nb -= n;
        v
    }

    fn fill(&mut self, n: u32) -> Result<(), String> {
        while self.nb < n {
            self.more_bits()?;
        }
        Ok(())
    }
}

enum BlockResult {
    /// The requested output size was reached; stop decoding.
    Filled,
    /// The block ended; read the next header (or finish for a final block).
    End,
}

struct Inflater<'a> {
    br: BitReader<'a>,
    out: Vec<u8>,
    want: usize,
    final_block: bool,
    h1: HuffmanDecoder,
    h2: HuffmanDecoder,
    fixed: HuffmanDecoder,
    bits: [u8; MAX_NUM_LIT + MAX_NUM_DIST],
    codebits: [u8; NUM_CODES],
}

impl<'a> Inflater<'a> {
    fn new(data: &'a [u8], want: usize) -> Self {
        Self {
            br: BitReader::new(data),
            out: Vec::with_capacity(want.min(1 << 20)),
            want,
            final_block: false,
            h1: HuffmanDecoder::new(),
            h2: HuffmanDecoder::new(),
            fixed: fixed_huffman_decoder(),
            bits: [0; MAX_NUM_LIT + MAX_NUM_DIST],
            codebits: [0; NUM_CODES],
        }
    }

    fn filled(&self) -> bool {
        self.out.len() >= self.want
    }

    fn run(&mut self) -> Result<(), String> {
        loop {
            if self.filled() {
                return Ok(());
            }
            match self.next_block()? {
                BlockResult::Filled => return Ok(()),
                BlockResult::End => {
                    if self.final_block {
                        self.check_trailer()?;
                        return Ok(());
                    }
                }
            }
        }
    }

    /// After the final block, Go's zlib reader checks the four-byte Adler-32
    /// before reporting EOF. A short but valid stream therefore still becomes
    /// `unexpected EOF` at the caller.
    fn check_trailer(&mut self) -> Result<(), String> {
        // The deflate reader can hold padding bits from the final byte, but no
        // unread bytes: the trailer starts at the next byte.
        let mut trailer = [0u8; 4];
        for slot in trailer.iter_mut() {
            *slot = self
                .br
                .src
                .read_byte()
                .ok_or_else(|| "unexpected EOF".to_string())?;
        }
        let checksum = u32::from_be_bytes(trailer);
        if checksum != super::adler32(&self.out) {
            return Err("zlib: invalid checksum".to_string());
        }
        Err("unexpected EOF".to_string())
    }

    fn next_block(&mut self) -> Result<BlockResult, String> {
        self.br.fill(3)?;
        self.final_block = self.br.b & 1 == 1;
        self.br.b >>= 1;
        let typ = self.br.b & 3;
        self.br.b >>= 2;
        self.br.nb -= 3;
        match typ {
            0 => self.data_block(),
            1 => self.huffman_block(true),
            2 => {
                self.read_huffman()?;
                self.huffman_block(false)
            }
            _ => Err(self.br.corrupt()),
        }
    }

    /// `dataBlock` in Go: an uncompressed block.
    fn data_block(&mut self) -> Result<BlockResult, String> {
        self.br.b = 0;
        self.br.nb = 0;
        let pos = self.br.src.pos;
        if self.br.src.data.len() - pos < 4 {
            self.br.src.pos = self.br.src.data.len();
            return Err("unexpected EOF".to_string());
        }
        let n = self.br.src.data[pos] as usize | (self.br.src.data[pos + 1] as usize) << 8;
        let nn = self.br.src.data[pos + 2] as usize | (self.br.src.data[pos + 3] as usize) << 8;
        self.br.src.pos += 4;
        if nn as u16 != !(n as u16) {
            return Err(self.br.corrupt());
        }
        if n == 0 {
            return Ok(BlockResult::End);
        }
        for _ in 0..n {
            let Some(b) = self.br.src.read_byte() else {
                return Err("unexpected EOF".to_string());
            };
            self.out.push(b);
            if self.filled() {
                return Ok(BlockResult::Filled);
            }
        }
        Ok(BlockResult::End)
    }

    /// `readHuffman` in Go: the RFC 1951 3.2.7 dynamic tables.
    fn read_huffman(&mut self) -> Result<(), String> {
        self.br.fill(14)?;
        let nlit = (self.br.b & 0x1F) as usize + 257;
        if nlit > MAX_NUM_LIT {
            return Err(self.br.corrupt());
        }
        self.br.b >>= 5;
        let ndist = (self.br.b & 0x1F) as usize + 1;
        if ndist > MAX_NUM_DIST {
            return Err(self.br.corrupt());
        }
        self.br.b >>= 5;
        let nclen = (self.br.b & 0xF) as usize + 4;
        self.br.b >>= 4;
        self.br.nb -= 14;

        for &order in &CODE_ORDER[..nclen] {
            self.br.fill(3)?;
            self.codebits[order] = (self.br.b & 0x7) as u8;
            self.br.b >>= 3;
            self.br.nb -= 3;
        }
        for &order in &CODE_ORDER[nclen..NUM_CODES] {
            self.codebits[order] = 0;
        }
        if !self.h1.init(&self.codebits) {
            return Err(self.br.corrupt());
        }

        let n = nlit + ndist;
        let mut i = 0usize;
        while i < n {
            let x = self.br.huff_sym(&self.h1)?;
            if x < 16 {
                self.bits[i] = x as u8;
                i += 1;
                continue;
            }
            let (rep, nb, b) = match x {
                16 => {
                    if i == 0 {
                        return Err(self.br.corrupt());
                    }
                    (3usize, 2u32, self.bits[i - 1])
                }
                17 => (3, 3, 0),
                18 => (11, 7, 0),
                _ => return Err("flate: internal error: unexpected length code".to_string()),
            };
            self.br.fill(nb)?;
            let rep = rep + (self.br.take_bits(nb) as usize);
            if i + rep > n {
                return Err(self.br.corrupt());
            }
            for _ in 0..rep {
                self.bits[i] = b;
                i += 1;
            }
        }

        let (lit, dist) = (&self.bits[..nlit], &self.bits[nlit..nlit + ndist]);
        if !self.h1.init(lit) || !self.h2.init(dist) {
            return Err(self.br.corrupt());
        }
        // Keep the property that we never read extra bytes after the stream:
        // every block ends with the EOB marker.
        if self.h1.min < self.bits[256] as u32 {
            self.h1.min = self.bits[256] as u32;
        }
        Ok(())
    }

    /// `huffmanBlock` in Go, as a straight-line loop (the streaming resume
    /// state is unnecessary for a one-shot decode).
    fn huffman_block(&mut self, fixed: bool) -> Result<BlockResult, String> {
        loop {
            let v = if fixed {
                self.br.huff_sym(&self.fixed)?
            } else {
                self.br.huff_sym(&self.h1)?
            };
            match v {
                0..=255 => {
                    self.out.push(v as u8);
                    if self.filled() {
                        return Ok(BlockResult::Filled);
                    }
                    continue;
                }
                256 => return Ok(BlockResult::End),
                257..=285 => {}
                _ => return Err(self.br.corrupt()),
            }
            let (mut length, n) = length_for_symbol(v);
            if n > 0 {
                self.br.fill(n)?;
                length += self.br.take_bits(n) as usize;
            }
            let mut dist = if fixed {
                self.br.fill(5)?;
                let d = (self.br.b & 0x1F) as u8;
                self.br.b >>= 5;
                self.br.nb -= 5;
                (d.reverse_bits() >> 3) as usize
            } else {
                self.br.huff_sym(&self.h2)? as usize
            };
            if dist < 4 {
                dist += 1;
            } else if dist < MAX_NUM_DIST {
                let nb = (dist as u32 - 2) >> 1;
                let extra = ((dist & 1) as u32) << nb;
                self.br.fill(nb)?;
                let extra = extra | self.br.take_bits(nb);
                dist = (1usize << (nb + 1)) + 1 + extra as usize;
            } else {
                return Err(self.br.corrupt());
            }
            // No check on length; the encoding can be prescient.
            let hist = self.out.len().min(MAX_MATCH_OFFSET);
            if dist > hist {
                return Err(self.br.corrupt());
            }
            for _ in 0..length {
                let b = self.out[self.out.len() - dist];
                self.out.push(b);
                if self.filled() {
                    return Ok(BlockResult::Filled);
                }
            }
        }
    }
}

/// Go's length code arithmetic (`huffmanBlock`): (length, extra bits).
fn length_for_symbol(v: u32) -> (usize, u32) {
    match v {
        257..=264 => ((v - 257 + 3) as usize, 0),
        265..=268 => (((v - 265) * 2 + 11) as usize, 1),
        269..=272 => (((v - 269) * 4 + 19) as usize, 2),
        273..=276 => (((v - 273) * 8 + 35) as usize, 3),
        277..=280 => (((v - 277) * 16 + 67) as usize, 4),
        281..=284 => (((v - 281) * 32 + 131) as usize, 5),
        285 => (258, 0),
        _ => unreachable!(),
    }
}

/// `zlib.NewReader` plus `io.ReadFull(zr, make([]byte, want))`, with Go's error
/// strings and error classes.
pub(crate) fn zlib_decompress_exact(data: &[u8], want: usize) -> Result<Vec<u8>, ZlibError> {
    // zlib header (RFC 1950 section 2.2), as in compress/zlib/reader.go.
    if data.len() < 2 {
        return Err(ZlibError::Open("unexpected EOF".to_string()));
    }
    let h = u16::from_be_bytes([data[0], data[1]]);
    if data[0] & 0x0f != 8 || data[0] >> 4 > 7 || !h.is_multiple_of(31) {
        return Err(ZlibError::Open("zlib: invalid header".to_string()));
    }
    let mut header_len = 2;
    if data[1] & 0x20 != 0 {
        if data.len() < 6 {
            return Err(ZlibError::Open("unexpected EOF".to_string()));
        }
        let dict = u32::from_be_bytes([data[2], data[3], data[4], data[5]]);
        // A nil dictionary checksums to 1; Go accepts that dictionary id.
        if dict != 1 {
            return Err(ZlibError::Open("zlib: invalid dictionary".to_string()));
        }
        header_len = 6;
    }
    // io.ReadFull with an empty buffer reads nothing.
    if want == 0 {
        return Ok(Vec::new());
    }
    let mut inflater = Inflater::new(&data[header_len..], want);
    inflater
        .run()
        .map_err(ZlibError::Read)
        .map(|()| inflater.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_go_and_flate2_streams() {
        for data in [
            &b""[..],
            b"a",
            b"abc",
            b"the quick brown fox jumps over the lazy dog",
        ] {
            let z = super::super::zlib_compress(data);
            let out = zlib_decompress_exact(&z, data.len()).unwrap();
            assert_eq!(out, data);
            // Asking for less than the stream holds is the ReadFull shape.
            let out = zlib_decompress_exact(&z, data.len().min(3)).unwrap();
            assert_eq!(&out[..], &data[..data.len().min(3)]);
        }
    }

    #[test]
    fn reports_go_header_and_checksum_errors() {
        assert_eq!(
            zlib_decompress_exact(b"", 1).unwrap_err(),
            ZlibError::Open("unexpected EOF".into())
        );
        assert_eq!(
            zlib_decompress_exact(&[0x78, 0x9d], 1).unwrap_err(),
            ZlibError::Open("zlib: invalid header".into())
        );
        let mut short = super::super::zlib_compress(b"hello");
        short.truncate(6);
        assert_eq!(
            zlib_decompress_exact(&short, 5).unwrap_err(),
            ZlibError::Read("unexpected EOF".into())
        );
    }
}
