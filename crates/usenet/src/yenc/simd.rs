// Derived from usenet-rs (MIT), https://github.com/AugusDogus/usenet-rs src/yenc.rs at 88af673. See LICENSES/usenet-rs-MIT.txt.
//! The SIMD classifiers and the kernel dispatch: the only `unsafe` code in `crates/usenet/`.
#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
use super::Scalar;
use super::{run, DecodeEnd, DecoderState, Kernel};

/// Runs the data loop on `kernel`, which must be one [`Kernel::best`] or
/// [`Kernel::available`] returned on this CPU.
pub(super) fn decode(
    kernel: Kernel,
    src: &[u8],
    dst: &mut Vec<u8>,
    state: &mut DecoderState,
) -> (usize, DecodeEnd) {
    match kernel {
        #[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
        Kernel::Scalar => run::<Scalar>(src, dst, state),
        #[cfg(target_arch = "x86_64")]
        Kernel::Sse2 => run::<x86::Sse2>(src, dst, state),
        // SAFETY: `Kernel::Avx2` is only produced after `is_x86_feature_detected!("avx2")`.
        #[cfg(target_arch = "x86_64")]
        Kernel::Avx2 => unsafe { x86::run_avx2(src, dst, state) },
        #[cfg(target_arch = "aarch64")]
        Kernel::Neon => run::<neon::Neon>(src, dst, state),
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::{
        __m128i, __m256i, _mm256_cmpeq_epi8, _mm256_loadu_si256, _mm256_movemask_epi8,
        _mm256_set1_epi8, _mm256_storeu_si256, _mm256_sub_epi8, _mm_cmpeq_epi8, _mm_loadu_si128,
        _mm_movemask_epi8, _mm_set1_epi8, _mm_storeu_si128, _mm_sub_epi8,
    };

    use super::super::{run, Classify, DecodeEnd, DecoderState, Masks, CHUNK};

    pub(super) struct Sse2;

    impl Classify for Sse2 {
        const SIMD: bool = true;
        #[inline(always)]
        fn classify(chunk: &[u8; CHUNK], out: &mut [u8; 2 * CHUNK]) -> Masks {
            let mut m = Masks::default();
            for k in 0..CHUNK / 16 {
                // SAFETY: `16 * k + 16 <= CHUNK`, so both 16-byte accesses are in bounds,
                // and SSE2 is part of every x86_64 CPU.
                unsafe {
                    let v = _mm_loadu_si128(chunk.as_ptr().add(16 * k).cast::<__m128i>());
                    let mask = |c: u8| {
                        let bits = _mm_movemask_epi8(_mm_cmpeq_epi8(v, _mm_set1_epi8(c as i8)));
                        u64::from(bits as u16) << (16 * k)
                    };
                    m.eq |= mask(b'=');
                    m.cr |= mask(b'\r');
                    m.lf |= mask(b'\n');
                    m.dot |= mask(b'.');
                    let minus42 = _mm_sub_epi8(v, _mm_set1_epi8(42));
                    _mm_storeu_si128(out.as_mut_ptr().add(16 * k).cast::<__m128i>(), minus42);
                }
            }
            m
        }
    }

    struct Avx2;

    impl Classify for Avx2 {
        const SIMD: bool = true;
        #[inline(always)]
        fn classify(chunk: &[u8; CHUNK], out: &mut [u8; 2 * CHUNK]) -> Masks {
            let mut m = Masks::default();
            for k in 0..CHUNK / 32 {
                // SAFETY: `32 * k + 32 <= CHUNK`, so both 32-byte accesses are in bounds,
                // and this is only reached through `run_avx2`, whose caller checked AVX2.
                unsafe {
                    let v = _mm256_loadu_si256(chunk.as_ptr().add(32 * k).cast::<__m256i>());
                    let mask = |c: u8| {
                        let bits =
                            _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, _mm256_set1_epi8(c as i8)));
                        u64::from(bits as u32) << (32 * k)
                    };
                    m.eq |= mask(b'=');
                    m.cr |= mask(b'\r');
                    m.lf |= mask(b'\n');
                    m.dot |= mask(b'.');
                    let minus42 = _mm256_sub_epi8(v, _mm256_set1_epi8(42));
                    _mm256_storeu_si256(out.as_mut_ptr().add(32 * k).cast::<__m256i>(), minus42);
                }
            }
            m
        }
    }

    /// # Safety
    ///
    /// The CPU must support AVX2.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn run_avx2(
        src: &[u8],
        dst: &mut Vec<u8>,
        state: &mut DecoderState,
    ) -> (usize, DecodeEnd) {
        run::<Avx2>(src, dst, state)
    }
}

#[cfg(target_arch = "aarch64")]
mod neon {
    use std::arch::aarch64::{
        uint8x16_t, vandq_u8, vceqq_u8, vdupq_n_u8, vgetq_lane_u64, vld1q_u8, vpaddq_u8,
        vreinterpretq_u64_u8, vst1q_u8, vsubq_u8,
    };

    use super::super::{Classify, Masks, CHUNK};

    pub(super) struct Neon;

    /// Bit `k` of the result is the top bit of byte `k` of the four vectors in turn.
    #[inline(always)]
    fn movemask(v: [uint8x16_t; 4]) -> u64 {
        const BITS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
        // SAFETY: `BITS` is 16 bytes, and NEON is part of every aarch64 CPU.
        unsafe {
            let bits = vld1q_u8(BITS.as_ptr());
            let [a, b, c, d] = v.map(|v| vandq_u8(v, bits));
            let sum = vpaddq_u8(vpaddq_u8(a, b), vpaddq_u8(c, d));
            let sum = vpaddq_u8(sum, sum);
            vgetq_lane_u64::<0>(vreinterpretq_u64_u8(sum))
        }
    }

    impl Classify for Neon {
        const SIMD: bool = true;
        #[inline(always)]
        fn classify(chunk: &[u8; CHUNK], out: &mut [u8; 2 * CHUNK]) -> Masks {
            // SAFETY: each load reads and each store writes 16 bytes at `16 * k` for
            // `k < 4`, inside the chunk and `out`, and NEON is part of every aarch64 CPU.
            unsafe {
                let v: [uint8x16_t; 4] =
                    std::array::from_fn(|k| vld1q_u8(chunk.as_ptr().add(16 * k)));
                let mask = |c: u8| movemask(v.map(|v| vceqq_u8(v, vdupq_n_u8(c))));
                let m = Masks {
                    eq: mask(b'='),
                    cr: mask(b'\r'),
                    lf: mask(b'\n'),
                    dot: mask(b'.'),
                };
                for (k, v) in v.into_iter().enumerate() {
                    vst1q_u8(out.as_mut_ptr().add(16 * k), vsubq_u8(v, vdupq_n_u8(42)));
                }
                m
            }
        }
    }
}
