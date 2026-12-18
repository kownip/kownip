// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/par2/src/field.rs at ec0ec457. See LICENSES/infinidysk-MIT.txt.
//! PAR2's GF(2^16), polynomial 0x1100b and primitive element 2.

use std::sync::LazyLock;

pub(super) static FIELD: LazyLock<Field> = LazyLock::new(Field::new);

/// Shared fixed tables take 458748 bytes, outside each repair's workspace budget.
pub(super) struct Field {
    log: Vec<u16>,
    exp: Vec<u16>,
    pub constants: Vec<u16>,
}

impl Field {
    fn new() -> Self {
        let mut log = vec![0; 65_536];
        let mut exp = vec![0; 131_070];
        let mut value = 1u32;
        for (index, entry) in exp[..65_535].iter_mut().enumerate() {
            let word = u16::try_from(value).expect("polynomial reduction keeps values below 65536");
            *entry = word;
            log[usize::from(word)] = u16::try_from(index).expect("field order is 65535");
            value <<= 1;
            if value & 0x1_0000 != 0 {
                value ^= 0x1_100b;
            }
        }
        exp.copy_within(..65_535, 65_535);
        let constants = (1..65_535)
            .filter(|n| n % 3 != 0 && n % 5 != 0 && n % 17 != 0 && n % 257 != 0)
            .map(|n| exp[n])
            .collect();
        Self {
            log,
            exp,
            constants,
        }
    }

    pub fn mul(&self, a: u16, b: u16) -> u16 {
        if a == 0 || b == 0 {
            0
        } else {
            self.exp[usize::from(self.log[usize::from(a)]) + usize::from(self.log[usize::from(b)])]
        }
    }

    pub fn inverse(&self, value: u16) -> u16 {
        debug_assert_ne!(value, 0, "only nonzero matrix pivots are inverted");
        self.exp[65_535 - usize::from(self.log[usize::from(value)])]
    }

    pub fn pow(&self, value: u16, exponent: u32) -> u16 {
        if exponent == 0 {
            return 1;
        }
        if value == 0 {
            return 0;
        }
        let power = u64::from(self.log[usize::from(value)]) * u64::from(exponent);
        self.exp[usize::try_from(power % 65_535).expect("field exponent is below 65535")]
    }
}

/// Multiplication of many words by one `coefficient`, through a table per byte of a word.
pub(super) struct Scale {
    coefficient: u16,
    low: [u16; 256],
    high: [u16; 256],
}

impl Scale {
    pub fn new(coefficient: u16) -> Self {
        let (mut low, mut high) = ([0; 256], [0; 256]);
        for (table, shift) in [(&mut low, 0), (&mut high, 8)] {
            for bit in 0..8 {
                let product = FIELD.mul(coefficient, 1 << (bit + shift));
                // Multiplication is linear: the products above a bit are those below it
                // plus the product of the bit.
                for below in 0..1usize << bit {
                    table[below | 1 << bit] = table[below] ^ product;
                }
            }
        }
        Self {
            coefficient,
            low,
            high,
        }
    }

    /// Adds `source` times the coefficient to `destination`. An odd last byte of
    /// `source` counts as a word with a zero after it.
    pub fn add(&self, destination: &mut [u8], source: &[u8]) {
        if self.coefficient == 0 {
            return;
        }
        let (words, rest) = source.as_chunks::<2>();
        let (out, out_rest) = destination.as_chunks_mut::<2>();
        for (out, word) in out.iter_mut().zip(words) {
            let product = self.low[usize::from(word[0])] ^ self.high[usize::from(word[1])];
            *out = (u16::from_le_bytes(*out) ^ product).to_le_bytes();
        }
        if let &[last] = rest {
            let product = self.low[usize::from(last)].to_le_bytes();
            let tail = out.get_mut(words.len()).map(<[u8; 2]>::as_mut_slice);
            for (out, byte) in tail.unwrap_or(out_rest).iter_mut().zip(product) {
                *out ^= byte;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Scale, FIELD};

    #[test]
    fn tables_match_polynomial_arithmetic() {
        for a in [0u16, 1, 2, 255, 256, 1025, 32_768, u16::MAX] {
            for b in 0..=u16::MAX {
                let (mut left, mut right, mut expected) = (u32::from(a), b, 0u32);
                for _ in 0..16 {
                    if right & 1 != 0 {
                        expected ^= left;
                    }
                    right >>= 1;
                    left <<= 1;
                    if left & 0x1_0000 != 0 {
                        left ^= 0x1_100b;
                    }
                }
                assert_eq!(u32::from(FIELD.mul(a, b)), expected);
            }
        }
        assert_eq!(FIELD.constants.len(), 32_768);
        assert_eq!(
            &FIELD.constants[..8],
            &[2, 4, 16, 128, 256, 2048, 8192, 16384]
        );
        for value in 1..=u16::MAX {
            assert_eq!(FIELD.mul(value, FIELD.inverse(value)), 1);
        }
    }

    #[test]
    fn scaled_words_match_single_products() {
        let source: Vec<u8> = (0..=255u8)
            .flat_map(|b| [b, b.wrapping_mul(7)])
            .chain([9])
            .collect();
        for coefficient in [0, 1, 2, 0x1234, u16::MAX] {
            let mut out = vec![0xa5; source.len() + 1];
            Scale::new(coefficient).add(&mut out, &source);
            for (i, pair) in out.chunks(2).enumerate() {
                let word = u16::from_le_bytes([
                    source[i * 2],
                    source.get(i * 2 + 1).copied().unwrap_or(0),
                ]);
                let expected = FIELD.mul(word, coefficient) ^ 0xa5a5;
                assert_eq!(u16::from_le_bytes([pair[0], pair[1]]), expected);
            }
        }
    }
}
