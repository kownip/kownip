//! The level-2..9 lazy-matching compressor, ported from Go's
//! `compress/flate/deflate.go`. Level 6 (Go's `DefaultCompression`) is what
//! `zlib.NewWriter` uses, and is the only level the index blob asks for.
//!
//! The port keeps Go's 64 KiB double window, hash chains, match search order,
//! token blocking and slide behaviour: every one of them changes the emitted
//! bytes.

use super::{
    bitwriter::BitWriter,
    token::{literal_token, match_token},
};

const LOG_WINDOW_SIZE: usize = 15;
const WINDOW_SIZE: usize = 1 << LOG_WINDOW_SIZE;
const WINDOW_MASK: usize = WINDOW_SIZE - 1;
const BASE_MATCH_LENGTH: i32 = 3;
const MIN_MATCH_LENGTH: i32 = 4;
const MAX_MATCH_LENGTH: i32 = 258;
const BASE_MATCH_OFFSET: i32 = 1;
const MAX_MATCH_OFFSET: usize = 1 << 15;
const MAX_FLATE_BLOCK_TOKENS: usize = 1 << 14;
const HASH_BITS: u32 = 17;
const HASH_SIZE: usize = 1 << HASH_BITS;
const HASH_MASK: usize = HASH_SIZE - 1;
const MAX_HASH_OFFSET: i64 = 1 << 24;
const SKIP_NEVER: i32 = i32::MAX;

/// `levels` in Go (level, good, lazy, nice, chain, fastSkipHashing).
const LEVELS: [(i32, i32, i32, i32, i32); 10] = [
    (0, 0, 0, 0, 0),
    (1, 0, 0, 0, 0),
    (2, 4, 0, 16, 8),
    (3, 4, 0, 32, 32),
    (4, 4, 4, 16, 16),
    (5, 8, 16, 32, 32),
    (6, 8, 16, 128, 128),
    (7, 8, 32, 128, 256),
    (8, 32, 128, 258, 1024),
    (9, 32, 258, 258, 4096),
];

/// Go's `fastSkipHashing`: `skipNever` from level 4 up, and 5/6 for levels
/// 2/3 (which also use a different match-selection rule).
const FAST_SKIP_HASHING: [i32; 10] = [
    0, 0, 5, 6, SKIP_NEVER, SKIP_NEVER, SKIP_NEVER, SKIP_NEVER, SKIP_NEVER, SKIP_NEVER,
];

const HASH_MUL: u32 = 0x1e35a7bd;

pub(crate) struct Compressor {
    good: i32,
    lazy: i32,
    nice: i32,
    chain: i32,
    fast_skip_hashing: i32,

    w: BitWriter,
    index: usize,
    window: Vec<u8>,
    window_end: usize,
    block_start: usize,
    byte_available: bool,
    sync: bool,
    tokens: Vec<u32>,

    length: i32,
    offset: i32,
    /// Go's `maxInsertIndex` is an `int` and goes negative for windows
    /// shorter than minMatchLength-1.
    max_insert_index: i64,

    chain_head: i64,
    hash_head: Vec<u32>,
    hash_prev: Vec<u32>,
    hash_offset: i64,
}

impl Compressor {
    pub fn new(level: i32) -> Result<Self, String> {
        let level = if level == -1 { 6 } else { level };
        if !(2..=9).contains(&level) {
            return Err(format!(
                "flate: invalid compression level {level}: want value in range [-2, 9]"
            ));
        }
        let (_, good, lazy, nice, chain) = LEVELS[level as usize];
        Ok(Self {
            good,
            lazy,
            nice,
            chain,
            fast_skip_hashing: FAST_SKIP_HASHING[level as usize],
            w: BitWriter::new(),
            index: 0,
            window: vec![0; 2 * WINDOW_SIZE],
            window_end: 0,
            block_start: 0,
            byte_available: false,
            sync: false,
            tokens: Vec::with_capacity(MAX_FLATE_BLOCK_TOKENS + 1),
            length: MIN_MATCH_LENGTH - 1,
            offset: 0,
            max_insert_index: 0,
            chain_head: -1,
            hash_head: vec![0; HASH_SIZE],
            hash_prev: vec![0; WINDOW_SIZE],
            hash_offset: 1,
        })
    }

    pub fn write_all(&mut self, mut b: &[u8]) {
        while !b.is_empty() {
            self.step();
            let n = self.fill_deflate(b);
            assert!(n > 0, "fillDeflate made no progress");
            b = &b[n..];
        }
    }

    pub fn close(&mut self) {
        self.sync = true;
        self.step();
        self.w.write_stored_header(0, true);
        self.w.flush();
    }

    fn step(&mut self) {
        // Levels 2-9 all use Go's lazy `deflate` step; the others are
        // rejected in `new`.
        self.deflate();
    }

    /// `fillDeflate` in Go.
    fn fill_deflate(&mut self, b: &[u8]) -> usize {
        if self.index >= 2 * WINDOW_SIZE - (MIN_MATCH_LENGTH as usize + MAX_MATCH_LENGTH as usize) {
            // Shift the window by windowSize.
            self.window.copy_within(WINDOW_SIZE..2 * WINDOW_SIZE, 0);
            self.index -= WINDOW_SIZE;
            self.window_end -= WINDOW_SIZE;
            if self.block_start >= WINDOW_SIZE {
                self.block_start -= WINDOW_SIZE;
            } else {
                self.block_start = i32::MAX as usize;
            }
            self.hash_offset += WINDOW_SIZE as i64;
            if self.hash_offset > MAX_HASH_OFFSET {
                let delta = self.hash_offset - 1;
                self.hash_offset -= delta;
                self.chain_head -= delta;
                for v in self.hash_prev.iter_mut() {
                    if *v as i64 > delta {
                        *v = (*v as i64 - delta) as u32;
                    } else {
                        *v = 0;
                    }
                }
                for v in self.hash_head.iter_mut() {
                    if *v as i64 > delta {
                        *v = (*v as i64 - delta) as u32;
                    } else {
                        *v = 0;
                    }
                }
            }
        }
        let n = (self.window.len() - self.window_end).min(b.len());
        self.window[self.window_end..self.window_end + n].copy_from_slice(&b[..n]);
        self.window_end += n;
        n
    }

    /// `writeBlock` in Go (the compressor method): hand the queued tokens and
    /// the covered input window to the block writer.
    fn write_block_tokens(&mut self, index: usize) {
        if index > 0 {
            if self.block_start <= index {
                let (start, end) = (self.block_start, index);
                self.block_start = index;
                self.w
                    .write_block(&self.tokens, false, Some(&self.window[start..end]));
            } else {
                self.block_start = index;
                self.w.write_block(&self.tokens, false, None);
            }
        }
    }

    /// `findMatch` in Go.
    fn find_match(
        &self,
        pos: usize,
        prev_head: usize,
        prev_length: i32,
        lookahead: usize,
    ) -> Option<(i32, i32)> {
        let min_match_look = (MAX_MATCH_LENGTH as usize).min(lookahead);
        let win = &self.window[0..pos + min_match_look];

        let mut nice = (win.len() - pos) as i32;
        if self.nice < nice {
            nice = self.nice;
        }

        let mut tries = self.chain;
        let mut length = prev_length;
        if length >= self.good {
            tries >>= 2;
        }

        let mut w_end = win[pos + length as usize];
        let min_index = pos as i64 - WINDOW_SIZE as i64;
        let mut i = prev_head as i64;
        let mut offset = 0i32;
        let mut ok = false;
        while tries > 0 {
            let ui = i as usize;
            if w_end == win[ui + length as usize] {
                let n = match_len(&win[ui..], &win[pos..], min_match_look);
                if n > length && (n > MIN_MATCH_LENGTH || pos as i64 - i <= 4096) {
                    length = n;
                    offset = pos as i32 - i as i32;
                    ok = true;
                    if n >= nice {
                        // Good enough; don't look for a better one.
                        break;
                    }
                    w_end = win[pos + n as usize];
                }
            }
            if i == min_index {
                // hashPrev[i & windowMask] has already been overwritten.
                break;
            }
            let next = self.hash_prev[ui & WINDOW_MASK] as i64 - self.hash_offset;
            if next < min_index || next < 0 {
                break;
            }
            i = next;
            tries -= 1;
        }
        if ok {
            Some((length, offset))
        } else {
            None
        }
    }

    /// `deflate` in Go: the lazy-matching main loop.
    fn deflate(&mut self) {
        if self.window_end - self.index < (MIN_MATCH_LENGTH + MAX_MATCH_LENGTH) as usize
            && !self.sync
        {
            return;
        }

        self.max_insert_index = self.window_end as i64 - (MIN_MATCH_LENGTH - 1) as i64;

        'outer: loop {
            assert!(self.index <= self.window_end);
            let lookahead = self.window_end - self.index;
            if lookahead < (MIN_MATCH_LENGTH + MAX_MATCH_LENGTH) as usize {
                if !self.sync {
                    break 'outer;
                }
                if lookahead == 0 {
                    // Flush the current output block, if any.
                    if self.byte_available {
                        // There is still one pending token to flush.
                        let lit = self.window[self.index - 1] as u32;
                        self.tokens.push(literal_token(lit));
                        self.byte_available = false;
                    }
                    if !self.tokens.is_empty() {
                        self.write_block_tokens(self.index);
                        self.tokens.clear();
                    }
                    break 'outer;
                }
            }

            if (self.index as i64) < self.max_insert_index {
                // Update the hash.
                let hash = hash4(&self.window[self.index..self.index + MIN_MATCH_LENGTH as usize]);
                let hh = hash as usize & HASH_MASK;
                self.chain_head = self.hash_head[hh] as i64;
                self.hash_prev[self.index & WINDOW_MASK] = self.chain_head as u32;
                self.hash_head[hh] = (self.index as i64 + self.hash_offset) as u32;
            }
            let prev_length = self.length;
            let prev_offset = self.offset;
            self.length = MIN_MATCH_LENGTH - 1;
            self.offset = 0;
            let mut min_index = self.index as i64 - WINDOW_SIZE as i64;
            if min_index < 0 {
                min_index = 0;
            }

            if self.chain_head - self.hash_offset >= min_index
                && (self.fast_skip_hashing != SKIP_NEVER
                    && lookahead > (MIN_MATCH_LENGTH - 1) as usize
                    || self.fast_skip_hashing == SKIP_NEVER
                        && lookahead > prev_length as usize
                        && prev_length < self.lazy)
            {
                if let Some((new_length, new_offset)) = self.find_match(
                    self.index,
                    (self.chain_head - self.hash_offset) as usize,
                    MIN_MATCH_LENGTH - 1,
                    lookahead,
                ) {
                    self.length = new_length;
                    self.offset = new_offset;
                }
            }

            if self.fast_skip_hashing != SKIP_NEVER && self.length >= MIN_MATCH_LENGTH
                || self.fast_skip_hashing == SKIP_NEVER
                    && prev_length >= MIN_MATCH_LENGTH
                    && self.length <= prev_length
            {
                // There was a match at the previous step and the current match
                // is not better: output the previous match.
                if self.fast_skip_hashing != SKIP_NEVER {
                    self.tokens.push(match_token(
                        (self.length - BASE_MATCH_LENGTH) as u32,
                        (self.offset - BASE_MATCH_OFFSET) as u32,
                    ));
                } else {
                    self.tokens.push(match_token(
                        (prev_length - BASE_MATCH_LENGTH) as u32,
                        (prev_offset - BASE_MATCH_OFFSET) as u32,
                    ));
                }
                // Insert in the hash table all strings up to the end of the
                // match.
                if self.length <= self.fast_skip_hashing {
                    let new_index = if self.fast_skip_hashing != SKIP_NEVER {
                        self.index + self.length as usize
                    } else {
                        self.index + prev_length as usize - 1
                    };
                    let mut index = self.index;
                    index += 1;
                    while index < new_index {
                        if (index as i64) < self.max_insert_index {
                            let hash =
                                hash4(&self.window[index..index + MIN_MATCH_LENGTH as usize]);
                            let hh = hash as usize & HASH_MASK;
                            self.hash_prev[index & WINDOW_MASK] = self.hash_head[hh];
                            self.hash_head[hh] = (index as i64 + self.hash_offset) as u32;
                        }
                        index += 1;
                    }
                    self.index = index;
                    if self.fast_skip_hashing == SKIP_NEVER {
                        self.byte_available = false;
                        self.length = MIN_MATCH_LENGTH - 1;
                    }
                } else {
                    // For matches this long we don't insert each item.
                    self.index += self.length as usize;
                }
                if self.tokens.len() == MAX_FLATE_BLOCK_TOKENS {
                    // The block includes the current character.
                    self.write_block_tokens(self.index);
                    self.tokens.clear();
                }
            } else {
                let mut i = self.index.saturating_sub(1);
                if self.fast_skip_hashing != SKIP_NEVER || self.byte_available {
                    if self.fast_skip_hashing != SKIP_NEVER {
                        i = self.index;
                    }
                    self.tokens.push(literal_token(self.window[i] as u32));
                    if self.tokens.len() == MAX_FLATE_BLOCK_TOKENS {
                        self.write_block_tokens(i + 1);
                        self.tokens.clear();
                    }
                }
                self.index += 1;
                if self.fast_skip_hashing == SKIP_NEVER {
                    self.byte_available = true;
                }
            }
        }
    }
}

/// `hash4` in Go.
fn hash4(b: &[u8]) -> u32 {
    ((b[3] as u32 | (b[2] as u32) << 8 | (b[1] as u32) << 16 | (b[0] as u32) << 24)
        .wrapping_mul(HASH_MUL))
        >> (32 - HASH_BITS)
}

/// `matchLen` in Go.
fn match_len(a: &[u8], b: &[u8], max: usize) -> i32 {
    let a = &a[..max];
    for (i, av) in a.iter().enumerate() {
        if b[i] != *av {
            return i as i32;
        }
    }
    max as i32
}

pub(crate) fn deflate_compress(data: &[u8], level: i32) -> Result<Vec<u8>, String> {
    let mut c = Compressor::new(level)?;
    c.write_all(data);
    c.close();
    Ok(std::mem::take(&mut c.w.out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash4_matches_go_definition() {
        assert_eq!(hash4(b"abcd"), {
            let hb = b'd' as u32 | (b'c' as u32) << 8 | (b'b' as u32) << 16 | (b'a' as u32) << 24;
            hb.wrapping_mul(HASH_MUL) >> (32 - HASH_BITS)
        });
        assert_ne!(hash4(b"abcde"), hash4(b"bcde"));
    }

    #[test]
    fn rejects_unported_levels() {
        assert!(Compressor::new(1).is_err());
        assert!(Compressor::new(0).is_err());
        assert!(Compressor::new(-2).is_err());
        assert!(Compressor::new(10).is_err());
        for level in [-1, 2, 3, 4, 5, 6, 7, 8, 9] {
            assert!(Compressor::new(level).is_ok(), "level {level}");
        }
    }

    #[test]
    fn hash_offset_reset_path_round_trips() {
        // More than maxHashOffset (16 MiB) of sliding input, so fillDeflate's
        // hash-table delta reset runs. Index payloads are far smaller; this
        // guards the transcription of a path the corpus never reaches.
        let data = vec![0x5au8; 17 << 20];
        let out = deflate_compress(&data, 6).unwrap();
        assert!(out.len() < data.len() / 32, "repetition compresses well");
        let mut decoder = flate2::read::DeflateDecoder::new(out.as_slice());
        let mut round = Vec::new();
        std::io::Read::read_to_end(&mut decoder, &mut round).unwrap();
        assert_eq!(round.len(), data.len());
        assert_eq!(round, data);
    }

    #[test]
    fn windows_slide_and_compress_long_input() {
        // Larger than the 64 KiB window so the slide path runs.
        let mut data = Vec::with_capacity(300_000);
        let mut x = 12345u32;
        for i in 0..300_000 {
            x = x.wrapping_mul(1103515245).wrapping_add(12345);
            // Mix runs and pseudo-random bytes.
            data.push(if i % 977 < 600 {
                b'a' + (i % 17) as u8
            } else {
                (x >> 16) as u8
            });
        }
        let out = deflate_compress(&data, 6).unwrap();
        assert!(out.len() < data.len());
        let mut decoder = flate2::read::DeflateDecoder::new(out.as_slice());
        let mut round = Vec::new();
        std::io::Read::read_to_end(&mut decoder, &mut round).unwrap();
        assert_eq!(round, data);
    }
}
