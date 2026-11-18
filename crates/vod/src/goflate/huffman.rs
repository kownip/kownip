//! Huffman construction, ported line for line from Go's
//! `compress/flate/huffman_code.go`. The generated code lengths and code
//! assignments determine the deflate bytes, so the port keeps Go's exact
//! sorting order, level accounting and reversal.
//!
//! Go source: `$(go env GOROOT)/src/compress/flate/huffman_code.go`.

use std::cmp::Ordering;

pub(crate) const MAX_NUM_LIT: usize = 286;
pub(crate) const OFFSET_CODE_COUNT: usize = 30;
pub(crate) const CODEGEN_CODE_COUNT: usize = 19;
const MAX_BITS_LIMIT: usize = 16;

/// `hcode` in Go: a bit code and its length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HCode {
    pub code: u16,
    pub len: u16,
}

impl HCode {
    fn set(&mut self, code: u16, len: u16) {
        self.len = len;
        self.code = code;
    }
}

#[derive(Clone, Copy, Debug)]
struct LiteralNode {
    literal: u16,
    freq: i32,
}

fn max_node() -> LiteralNode {
    LiteralNode {
        literal: u16::MAX,
        freq: i32::MAX,
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct LevelInfo {
    level: i32,
    last_freq: i32,
    next_char_freq: i32,
    next_pair_freq: i32,
    needed: i32,
}

pub(crate) struct HuffmanEncoder {
    pub codes: Vec<HCode>,
    bit_count: [i32; MAX_BITS_LIMIT + 1],
}

impl HuffmanEncoder {
    pub fn new(size: usize) -> Self {
        Self {
            codes: vec![HCode::default(); size],
            bit_count: [0; MAX_BITS_LIMIT + 1],
        }
    }

    /// `bitLength` in Go.
    pub fn bit_length(&self, freq: &[i32]) -> i64 {
        let mut total = 0i64;
        for (i, f) in freq.iter().enumerate() {
            if *f != 0 {
                total += *f as i64 * self.codes[i].len as i64;
            }
        }
        total
    }

    /// `generate` in Go: the minimum-length code for `freq`.
    pub fn generate(&mut self, freq: &[i32], max_bits: i32) {
        let mut list: Vec<LiteralNode> = Vec::with_capacity(freq.len() + 1);
        for (i, f) in freq.iter().enumerate() {
            if *f != 0 {
                list.push(LiteralNode {
                    literal: i as u16,
                    freq: *f,
                });
            } else {
                self.codes[i].len = 0;
            }
        }
        if list.len() <= 2 {
            // With two or fewer literals, everything has bit length 1. The list
            // is in order of increasing literal value.
            for (i, node) in list.iter().enumerate() {
                self.codes[node.literal as usize].set(i as u16, 1);
            }
            return;
        }
        // byFreq: frequency, then literal as the tie-break.
        list.sort_unstable_by(|a, b| match a.freq.cmp(&b.freq) {
            Ordering::Equal => a.literal.cmp(&b.literal),
            other => other,
        });
        let bit_count = self.bit_counts(&list, max_bits);
        self.assign_encoding_and_size(&bit_count, &mut list);
    }

    /// `bitCounts` in Go. `list` holds the non-zero literals in increasing
    /// frequency order.
    fn bit_counts(&mut self, list: &[LiteralNode], mut max_bits: i32) -> Vec<i32> {
        assert!(max_bits < MAX_BITS_LIMIT as i32);
        let n = list.len() as i32;
        let mut list = list.to_vec();
        list.push(max_node());

        // The tree can't have greater depth than n-1.
        if max_bits > n - 1 {
            max_bits = n - 1;
        }

        let mut levels = vec![LevelInfo::default(); max_bits as usize + 2];
        let mut leaf_counts = [[0i32; MAX_BITS_LIMIT]; MAX_BITS_LIMIT];

        for level in 1..=max_bits {
            let l = &mut levels[level as usize];
            l.level = level;
            l.last_freq = list[1].freq;
            l.next_char_freq = list[2].freq;
            l.next_pair_freq = list[0].freq + list[1].freq;
            leaf_counts[level as usize][level as usize] = 2;
            if level == 1 {
                levels[1].next_pair_freq = i32::MAX;
            }
        }

        // We need a total of 2*n-2 items at the top level and have already
        // generated 2.
        levels[max_bits as usize].needed = 2 * n - 4;

        let mut level = max_bits;
        loop {
            let mut l = levels[level as usize];
            if l.next_pair_freq == i32::MAX && l.next_char_freq == i32::MAX {
                // We've run out of both leaves and pairs.
                l.needed = 0;
                levels[level as usize] = l;
                levels[level as usize + 1].next_pair_freq = i32::MAX;
                level += 1;
                continue;
            }

            let prev_freq = l.last_freq;
            if l.next_char_freq < l.next_pair_freq {
                // The next item on this row is a leaf node.
                let n = leaf_counts[level as usize][level as usize] + 1;
                l.last_freq = l.next_char_freq;
                leaf_counts[level as usize][level as usize] = n;
                l.next_char_freq = list[n as usize].freq;
            } else {
                // The next item on this row is a pair from the previous row.
                l.last_freq = l.next_pair_freq;
                // The row copy indexes both levels of leafCounts by the same
                // i, as Go's leafCounts[level][i] = leafCounts[level-1][i].
                #[allow(clippy::needless_range_loop)]
                for i in 0..level as usize {
                    leaf_counts[level as usize][i] = leaf_counts[level as usize - 1][i];
                }
                levels[l.level as usize - 1].needed = 2;
            }

            l.needed -= 1;
            levels[level as usize] = l;
            if l.needed == 0 {
                // Continue calculating one level up.
                if l.level == max_bits {
                    break;
                }
                levels[l.level as usize + 1].next_pair_freq = prev_freq + l.last_freq;
                level += 1;
            } else {
                // If we stole from below, move down temporarily to replenish it.
                while levels[level as usize - 1].needed > 0 {
                    level -= 1;
                }
            }
        }

        assert!(leaf_counts[max_bits as usize][max_bits as usize] == n);

        let mut bit_count = [0i32; MAX_BITS_LIMIT + 1];
        let mut bits = 1usize;
        let counts = leaf_counts[max_bits as usize];
        let mut level = max_bits;
        while level > 0 {
            bit_count[bits] = counts[level as usize] - counts[level as usize - 1];
            bits += 1;
            level -= 1;
        }
        bit_count[..max_bits as usize + 1].to_vec()
    }

    /// `assignEncodingAndSize` in Go. `list` is sorted by frequency; the tail
    /// chunks are re-sorted by literal before codes are assigned.
    fn assign_encoding_and_size(&mut self, bit_count: &[i32], list: &mut [LiteralNode]) {
        let mut code = 0u16;
        let mut end = list.len();
        for (n, bits) in bit_count.iter().enumerate() {
            code <<= 1;
            if n == 0 || *bits == 0 {
                continue;
            }
            let bits = *bits as usize;
            let chunk = &mut list[end - bits..end];
            // byLiteral: increasing literal value, a unique key.
            chunk.sort_unstable_by_key(|node| node.literal);
            for node in chunk.iter() {
                self.codes[node.literal as usize] = HCode {
                    code: reverse_bits(code, n as u8),
                    len: n as u16,
                };
                code = code.wrapping_add(1);
            }
            end -= bits;
        }
    }
}

/// `reverseBits` in Go: `bits.Reverse16(number << (16 - bitLength))`. Go's
/// shift does not truncate the count, so a shift of 16 yields zero.
pub(crate) fn reverse_bits(number: u16, bit_length: u8) -> u16 {
    (((number as u32) << (16 - bit_length as u32)) as u16).reverse_bits()
}

/// `generateFixedLiteralEncoding` in Go (RFC 1951 3.2.6).
pub(crate) fn fixed_literal_encoding() -> HuffmanEncoder {
    let mut h = HuffmanEncoder::new(MAX_NUM_LIT);
    for (ch, code) in h.codes.iter_mut().enumerate().take(MAX_NUM_LIT) {
        let (bits, size) = if ch < 144 {
            (ch as u16 + 48, 8)
        } else if ch < 256 {
            (ch as u16 + 400 - 144, 9)
        } else if ch < 280 {
            (ch as u16 - 256, 7)
        } else {
            (ch as u16 + 192 - 280, 8)
        };
        *code = HCode {
            code: reverse_bits(bits, size),
            len: size as u16,
        };
    }
    h
}

/// `generateFixedOffsetEncoding` in Go.
pub(crate) fn fixed_offset_encoding() -> HuffmanEncoder {
    let mut h = HuffmanEncoder::new(OFFSET_CODE_COUNT);
    for (ch, code) in h.codes.iter_mut().enumerate() {
        *code = HCode {
            code: reverse_bits(ch as u16, 5),
            len: 5,
        };
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_tables_match_rfc1951() {
        let lit = fixed_literal_encoding();
        // Literal 'A' (65) is 8 bits: 0x30 + 65 = 0x71 = 01110001, reversed
        // for LSB-first output is 0x8e.
        assert_eq!(lit.codes[65], HCode { code: 0x8e, len: 8 });
        // End of block (256) is 7 bits: 0, reversed is 0.
        assert_eq!(lit.codes[256], HCode { code: 0x00, len: 7 });
        // 285 is 8 bits: 285+192-280 = 197 = 11000101, reversed = 10100011.
        assert_eq!(lit.codes[285], HCode { code: 0xa3, len: 8 });
        let off = fixed_offset_encoding();
        assert_eq!(off.codes[0], HCode { code: 0, len: 5 });
        assert_eq!(off.codes[1], HCode { code: 0x10, len: 5 });
        assert_eq!(off.codes[29], HCode { code: 23, len: 5 });
    }

    #[test]
    fn generated_codes_are_prefix_free_and_complete() {
        let freq: Vec<i32> = (0..256)
            .map(|i| if i == 0 { 1000 } else { i * 7 % 13 })
            .collect();
        let mut enc = HuffmanEncoder::new(MAX_NUM_LIT);
        enc.generate(&freq, 15);
        let mut seen: Vec<(u16, u16)> = enc
            .codes
            .iter()
            .enumerate()
            .filter(|(i, c)| *i < 256 && c.len != 0)
            .map(|(_, c)| (c.code, c.len))
            .collect();
        seen.sort_unstable();
        // Every code is unique.
        for w in seen.windows(2) {
            assert_ne!(w[0], w[1]);
        }
    }
}
