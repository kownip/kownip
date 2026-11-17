//! Deflate block writer, ported from Go's
//! `compress/flate/huffman_bit_writer.go`. The bit packing, buffer flush
//! points, codegen run-length encoding and block-size choice all affect the
//! output bytes, so they are transcribed rather than re-derived.

use super::{
    huffman::{
        fixed_literal_encoding, fixed_offset_encoding, HCode, HuffmanEncoder, CODEGEN_CODE_COUNT,
        MAX_NUM_LIT, OFFSET_CODE_COUNT,
    },
    token::{
        length_code, offset_code, CODEGEN_ORDER, END_BLOCK_MARKER, LENGTH_CODES_START,
        LENGTH_EXTRA_BITS, LENGTH_SHIFT, MATCH_TYPE, OFFSET_EXTRA_BITS,
    },
};

const BAD_CODE: u8 = 255;
/// Flush the byte buffer once it holds this many bytes.
const BUFFER_FLUSH_SIZE: usize = 240;
/// Output byte buffer size; room for a 6-byte write past the flush point.
const BUFFER_SIZE: usize = BUFFER_FLUSH_SIZE + 8;
const MAX_STORE_BLOCK_SIZE: usize = 65535;

pub(crate) struct BitWriter {
    bits: u64,
    nbits: u32,
    bytes: [u8; BUFFER_SIZE],
    codegen_freq: [i32; CODEGEN_CODE_COUNT],
    nbytes: usize,
    literal_freq: [i32; MAX_NUM_LIT],
    offset_freq: [i32; OFFSET_CODE_COUNT],
    codegen: Vec<u8>,
    literal_encoding: HuffmanEncoder,
    offset_encoding: HuffmanEncoder,
    codegen_encoding: HuffmanEncoder,
    fixed_literal: HuffmanEncoder,
    fixed_offset: HuffmanEncoder,
    pub out: Vec<u8>,
}

impl BitWriter {
    pub fn new() -> Self {
        Self {
            bits: 0,
            nbits: 0,
            bytes: [0; BUFFER_SIZE],
            codegen_freq: [0; CODEGEN_CODE_COUNT],
            nbytes: 0,
            literal_freq: [0; MAX_NUM_LIT],
            offset_freq: [0; OFFSET_CODE_COUNT],
            codegen: vec![0; MAX_NUM_LIT + OFFSET_CODE_COUNT + 1],
            literal_encoding: HuffmanEncoder::new(MAX_NUM_LIT),
            offset_encoding: HuffmanEncoder::new(OFFSET_CODE_COUNT),
            codegen_encoding: HuffmanEncoder::new(CODEGEN_CODE_COUNT),
            fixed_literal: fixed_literal_encoding(),
            fixed_offset: fixed_offset_encoding(),
            out: Vec::new(),
        }
    }

    /// `flush` in Go: emit any whole bytes held in the bit buffer.
    pub fn flush(&mut self) {
        let mut n = self.nbytes;
        while self.nbits != 0 {
            self.bytes[n] = self.bits as u8;
            self.bits >>= 8;
            if self.nbits > 8 {
                self.nbits -= 8;
            } else {
                self.nbits = 0;
            }
            n += 1;
        }
        self.bits = 0;
        self.out.extend_from_slice(&self.bytes[..n]);
        self.nbytes = 0;
    }

    /// `writeBits` in Go. `b` is sign-extended like Go's `uint64(int32)`.
    pub fn write_bits(&mut self, b: i32, nb: u32) {
        self.bits |= (b as i64 as u64) << self.nbits;
        self.nbits += nb;
        if self.nbits >= 48 {
            let bits = self.bits;
            self.bits >>= 48;
            self.nbits -= 48;
            let mut n = self.nbytes;
            self.bytes[n] = bits as u8;
            self.bytes[n + 1] = (bits >> 8) as u8;
            self.bytes[n + 2] = (bits >> 16) as u8;
            self.bytes[n + 3] = (bits >> 24) as u8;
            self.bytes[n + 4] = (bits >> 32) as u8;
            self.bytes[n + 5] = (bits >> 40) as u8;
            n += 6;
            if n >= BUFFER_FLUSH_SIZE {
                self.out.extend_from_slice(&self.bytes[..n]);
                n = 0;
            }
            self.nbytes = n;
        }
    }

    fn write_code(&mut self, c: HCode) {
        self.write_bits(c.code as i32, c.len as u32);
    }

    /// `writeBytes` in Go: raw bytes after aligning the bit stream.
    fn write_bytes(&mut self, bytes: &[u8]) {
        assert_eq!(self.nbits & 7, 0, "writeBytes with unfinished bits");
        let mut n = self.nbytes;
        while self.nbits != 0 {
            self.bytes[n] = self.bits as u8;
            self.bits >>= 8;
            self.nbits -= 8;
            n += 1;
        }
        if n != 0 {
            self.out.extend_from_slice(&self.bytes[..n]);
        }
        self.nbytes = 0;
        self.out.extend_from_slice(bytes);
    }

    /// `generateCodegen` in Go: the RFC 1951 3.2.7 run-length encoding of the
    /// concatenated literal and offset code lengths.
    fn generate_codegen(&mut self, num_literals: usize, num_offsets: usize) {
        self.codegen_freq = [0; CODEGEN_CODE_COUNT];
        let mut cg = self.codegen.clone();
        for (slot, code) in cg
            .iter_mut()
            .zip(&self.literal_encoding.codes)
            .take(num_literals)
        {
            *slot = code.len as u8;
        }
        for i in 0..num_offsets {
            cg[num_literals + i] = self.offset_encoding.codes[i].len as u8;
        }
        cg[num_literals + num_offsets] = BAD_CODE;

        let mut size = cg[0];
        let mut count = 1i32;
        let mut out_index = 0usize;
        let mut in_index = 1usize;
        while size != BAD_CODE {
            let next_size = cg[in_index];
            in_index += 1;
            if next_size == size {
                count += 1;
                continue;
            }
            if size != 0 {
                cg[out_index] = size;
                out_index += 1;
                self.codegen_freq[size as usize] += 1;
                count -= 1;
                while count >= 3 {
                    let mut n = 6;
                    if n > count {
                        n = count;
                    }
                    cg[out_index] = 16;
                    out_index += 1;
                    cg[out_index] = (n - 3) as u8;
                    out_index += 1;
                    self.codegen_freq[16] += 1;
                    count -= n;
                }
            } else {
                while count >= 11 {
                    let mut n = 138;
                    if n > count {
                        n = count;
                    }
                    cg[out_index] = 18;
                    out_index += 1;
                    cg[out_index] = (n - 11) as u8;
                    out_index += 1;
                    self.codegen_freq[18] += 1;
                    count -= n;
                }
                if count >= 3 {
                    // count >= 3 && count <= 10
                    cg[out_index] = 17;
                    out_index += 1;
                    cg[out_index] = (count - 3) as u8;
                    out_index += 1;
                    self.codegen_freq[17] += 1;
                    count = 0;
                }
            }
            count -= 1;
            while count >= 0 {
                cg[out_index] = size;
                out_index += 1;
                self.codegen_freq[size as usize] += 1;
                count -= 1;
            }
            size = next_size;
            count = 1;
        }
        cg[out_index] = BAD_CODE;
        self.codegen = cg;
    }

    /// `dynamicSize` in Go.
    fn dynamic_size(&self, extra_bits: i64) -> (i64, usize) {
        let mut num_codegens = CODEGEN_CODE_COUNT;
        while num_codegens > 4 && self.codegen_freq[CODEGEN_ORDER[num_codegens - 1] as usize] == 0 {
            num_codegens -= 1;
        }
        let header = 3
            + 5
            + 5
            + 4
            + (3 * num_codegens) as i64
            + self.codegen_encoding.bit_length(&self.codegen_freq)
            + self.codegen_freq[16] as i64 * 2
            + self.codegen_freq[17] as i64 * 3
            + self.codegen_freq[18] as i64 * 7;
        let size = header
            + self.literal_encoding.bit_length(&self.literal_freq)
            + self.offset_encoding.bit_length(&self.offset_freq)
            + extra_bits;
        (size, num_codegens)
    }

    /// `fixedSize` in Go.
    fn fixed_size(&self, extra_bits: i64) -> i64 {
        3 + self.fixed_literal.bit_length(&self.literal_freq)
            + self.fixed_offset.bit_length(&self.offset_freq)
            + extra_bits
    }

    /// `storedSize` in Go.
    fn stored_size(&self, input: Option<&[u8]>) -> (i64, bool) {
        match input {
            None => (0, false),
            Some(inp) if inp.len() <= MAX_STORE_BLOCK_SIZE => ((inp.len() + 5) as i64 * 8, true),
            Some(_) => (0, false),
        }
    }

    fn write_dynamic_header(
        &mut self,
        num_literals: usize,
        num_offsets: usize,
        num_codegens: usize,
        is_eof: bool,
    ) {
        let first_bits: i32 = if is_eof { 5 } else { 4 };
        self.write_bits(first_bits, 3);
        self.write_bits(num_literals as i32 - 257, 5);
        self.write_bits(num_offsets as i32 - 1, 5);
        self.write_bits(num_codegens as i32 - 4, 4);

        for &order in &CODEGEN_ORDER[..num_codegens] {
            let value = self.codegen_encoding.codes[order as usize].len;
            self.write_bits(value as i32, 3);
        }

        let mut i = 0usize;
        loop {
            let code_word = self.codegen[i];
            i += 1;
            if code_word == BAD_CODE {
                break;
            }
            let code = self.codegen_encoding.codes[code_word as usize];
            self.write_code(code);
            match code_word {
                16 => {
                    self.write_bits(self.codegen[i] as i32, 2);
                    i += 1;
                }
                17 => {
                    self.write_bits(self.codegen[i] as i32, 3);
                    i += 1;
                }
                18 => {
                    self.write_bits(self.codegen[i] as i32, 7);
                    i += 1;
                }
                _ => {}
            }
        }
    }

    /// `writeStoredHeader` in Go.
    pub fn write_stored_header(&mut self, length: usize, is_eof: bool) {
        let flag: i32 = if is_eof { 1 } else { 0 };
        self.write_bits(flag, 3);
        self.flush();
        self.write_bits(length as i32, 16);
        self.write_bits(!(length as u16) as i32, 16);
    }

    fn write_fixed_header(&mut self, is_eof: bool) {
        let value: i32 = if is_eof { 3 } else { 2 };
        self.write_bits(value, 3);
    }

    /// `indexTokens` in Go: build the histograms and both Huffman tables.
    fn index_tokens(&mut self, tokens: &[u32]) -> (usize, usize) {
        self.literal_freq = [0; MAX_NUM_LIT];
        self.offset_freq = [0; OFFSET_CODE_COUNT];

        for &t in tokens {
            if t < MATCH_TYPE {
                self.literal_freq[t as usize] += 1;
                continue;
            }
            let length = (t - MATCH_TYPE) >> LENGTH_SHIFT;
            let offset = t & ((1 << LENGTH_SHIFT) - 1);
            self.literal_freq[LENGTH_CODES_START + length_code(length) as usize] += 1;
            self.offset_freq[offset_code(offset) as usize] += 1;
        }

        let mut num_literals = MAX_NUM_LIT;
        while self.literal_freq[num_literals - 1] == 0 {
            num_literals -= 1;
        }
        let mut num_offsets = OFFSET_CODE_COUNT;
        while num_offsets > 0 && self.offset_freq[num_offsets - 1] == 0 {
            num_offsets -= 1;
        }
        if num_offsets == 0 {
            // No match at all: keep one offset so the tree can be encoded.
            self.offset_freq[0] = 1;
            num_offsets = 1;
        }
        self.literal_encoding.generate(&self.literal_freq, 15);
        self.offset_encoding.generate(&self.offset_freq, 15);
        (num_literals, num_offsets)
    }

    /// `writeBlock` in Go: pick fixed, dynamic or stored, whichever is
    /// smallest, then emit the tokens.
    pub fn write_block(&mut self, tokens: &[u32], eof: bool, input: Option<&[u8]>) {
        let mut toks = Vec::with_capacity(tokens.len() + 1);
        toks.extend_from_slice(tokens);
        toks.push(END_BLOCK_MARKER);
        let (num_literals, num_offsets) = self.index_tokens(&toks);

        let mut extra_bits = 0i64;
        let (stored_size, storable) = self.stored_size(input);
        if storable {
            // Only lengths from 265 up carry extra bits, and offsets from 4.
            for length_code in LENGTH_CODES_START + 8..num_literals {
                extra_bits += self.literal_freq[length_code] as i64
                    * LENGTH_EXTRA_BITS[length_code - LENGTH_CODES_START] as i64;
            }
            // Go's `for i := 4; i < numOffsets; i++`: the range is empty below 4.
            for (freq, extra) in self
                .offset_freq
                .iter()
                .zip(&OFFSET_EXTRA_BITS)
                .skip(4)
                .take(num_offsets.saturating_sub(4))
            {
                extra_bits += *freq as i64 * *extra as i64;
            }
        }

        // Fixed Huffman baseline.
        let mut size = self.fixed_size(extra_bits);

        // Dynamic Huffman?
        self.generate_codegen(num_literals, num_offsets);
        self.codegen_encoding.generate(&self.codegen_freq, 7);
        let (dynamic_size, num_codegens) = self.dynamic_size(extra_bits);
        let mut use_dynamic = false;
        if dynamic_size < size {
            size = dynamic_size;
            use_dynamic = true;
        }

        // Stored bytes?
        if storable && stored_size < size {
            let inp = input.expect("storable implies input");
            self.write_stored_header(inp.len(), eof);
            self.write_bytes(inp);
            return;
        }

        if use_dynamic {
            self.write_dynamic_header(num_literals, num_offsets, num_codegens, eof);
        } else {
            self.write_fixed_header(eof);
        }
        self.write_tokens(&toks, use_dynamic);
    }

    fn write_tokens(&mut self, tokens: &[u32], use_dynamic: bool) {
        let (le, oe) = if use_dynamic {
            (
                self.literal_encoding.codes.clone(),
                self.offset_encoding.codes.clone(),
            )
        } else {
            (
                self.fixed_literal.codes.clone(),
                self.fixed_offset.codes.clone(),
            )
        };
        for &t in tokens {
            if t < MATCH_TYPE {
                self.write_code(le[t as usize]);
                continue;
            }
            // Write the length.
            let length = (t - MATCH_TYPE) >> LENGTH_SHIFT;
            let lc = length_code(length) as usize;
            self.write_code(le[lc + LENGTH_CODES_START]);
            let extra_length_bits = LENGTH_EXTRA_BITS[lc] as u32;
            if extra_length_bits > 0 {
                let extra_length = (length - super::token::LENGTH_BASE[lc]) as i32;
                self.write_bits(extra_length, extra_length_bits);
            }
            // Write the offset.
            let offset = t & ((1 << LENGTH_SHIFT) - 1);
            let oc = offset_code(offset) as usize;
            self.write_code(oe[oc]);
            let extra_offset_bits = OFFSET_EXTRA_BITS[oc] as u32;
            if extra_offset_bits > 0 {
                let extra_offset = (offset - super::token::OFFSET_BASE[oc]) as i32;
                self.write_bits(extra_offset, extra_offset_bits);
            }
        }
    }
}
