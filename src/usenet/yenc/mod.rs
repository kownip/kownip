// SIMD data loop derived from usenet-rs (MIT), https://github.com/AugusDogus/usenet-rs src/yenc.rs at 88af673. See LICENSES/usenet-rs-MIT.txt.
//! yEnc decoding of raw NNTP article bodies, in chunks as they arrive.
//!
//! [`decode_incremental`] undoes NNTP dot-stuffing and yEnc escaping together and stops
//! at a `=y` control line or at the article terminator. Its rules are rapidyenc's (the C
//! decoder this replaces), so articles decode to the same bytes:
//!
//! - `\r` and `\n` are dropped wherever they are not escaped.
//! - A line starts only after `\r\n` (and at the start of the data). There a `.` is
//!   dot-stuffing and dropped, `.\r\n` ends the article, and `=y` (or `.=y`) opens a
//!   control line.
//! - `=` escapes the next byte, whatever it is. An escaped `\r` is decoded and then also
//!   read as a `\r`, so it can still begin `\r\n.`.
//!
//! The scalar state machine defines these rules. SIMD kernels (SSE2 or AVX2 on x86_64,
//! NEON on aarch64; `simd`) decode 64-byte chunks that hold none of the rare sequences
//! and leave every other chunk to the state machine, so every kernel decodes the same
//! bytes.

mod simd;
#[cfg(test)]
mod tests;

const CHUNK: usize = 64;

/// Decoder state carried between the chunks of one article body.
///
/// Start each article's data, and the data after each control line, with
/// [`DecoderState::default`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DecoderState(State);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    /// At a line start: after `\r\n`, or before the first byte.
    #[default]
    Crlf,
    /// After an `=` whose escaped byte comes next.
    Eq,
    /// After a `\r`.
    Cr,
    /// Inside a line.
    None,
    /// After `\r\n.`.
    CrlfDot,
    /// After `\r\n.\r`.
    CrlfDotCr,
    /// After `\r\n=` or `\r\n.=`.
    CrlfEq,
}

/// Where [`decode_incremental`] stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeEnd {
    /// The input (or the spare capacity of the output) ran out first.
    None,
    /// `=y` at a line start; the input was consumed through the `y`.
    Control,
    /// `\r\n.\r\n`; the input was consumed through the final `\n`.
    Article,
}

/// Decodes dot-stuffed yEnc from `src` into the spare capacity of `dst`, stopping at a
/// `=y` control line or the NNTP terminator.
///
/// Consumes at most `dst.capacity() - dst.len()` bytes, so reserve before calling; the
/// decoded output never exceeds the input, so `dst` never reallocates. Returns the number
/// of `src` bytes consumed.
pub fn decode_incremental(
    src: &[u8],
    dst: &mut Vec<u8>,
    state: &mut DecoderState,
) -> (usize, DecodeEnd) {
    simd::decode(Kernel::best(), src, dst, state)
}

/// Continues a standard CRC-32 (IEEE, as yEnc and PAR2 use it) over `data`. Pass `0` for
/// the first chunk.
pub fn crc32(crc: u32, data: &[u8]) -> u32 {
    let mut hasher = crc32fast::Hasher::new_with_initial(crc);
    hasher.update(data);
    hasher.finalize()
}

/// One way to run the data loop.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kernel {
    #[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
    Scalar,
    #[cfg(target_arch = "x86_64")]
    Sse2,
    #[cfg(target_arch = "x86_64")]
    Avx2,
    #[cfg(target_arch = "aarch64")]
    Neon,
}

impl Kernel {
    /// The fastest kernel this CPU runs.
    fn best() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            if std::arch::is_x86_feature_detected!("avx2") {
                Self::Avx2
            } else {
                Self::Sse2
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            Self::Neon
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            Self::Scalar
        }
    }

    /// Every kernel this CPU runs.
    #[cfg(test)]
    fn available() -> Vec<Self> {
        let mut out = vec![Self::Scalar];
        #[cfg(target_arch = "x86_64")]
        {
            out.push(Self::Sse2);
            if std::arch::is_x86_feature_detected!("avx2") {
                out.push(Self::Avx2);
            }
        }
        #[cfg(target_arch = "aarch64")]
        out.push(Self::Neon);
        out
    }
}

/// Bit `k` of each mask is set when byte `k` of a chunk is that character.
#[derive(Clone, Copy, Default)]
struct Masks {
    eq: u64,
    cr: u64,
    lf: u64,
    dot: u64,
}

/// Classifies a chunk and writes each byte minus 42 to `out[..CHUNK]`.
trait Classify {
    /// False for the scalar kernel, which skips the chunk loop.
    const SIMD: bool;
    fn classify(chunk: &[u8; CHUNK], out: &mut [u8; 2 * CHUNK]) -> Masks;
}

#[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
struct Scalar;

#[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
impl Classify for Scalar {
    const SIMD: bool = false;
    fn classify(_: &[u8; CHUNK], _: &mut [u8; 2 * CHUNK]) -> Masks {
        Masks::default()
    }
}

#[inline(always)]
fn run<C: Classify>(src: &[u8], dst: &mut Vec<u8>, state: &mut DecoderState) -> (usize, DecodeEnd) {
    let len = src.len().min(dst.capacity() - dst.len());
    let mut scratch = [0u8; 2 * CHUNK];
    let mut i = 0;
    while i < len {
        if C::SIMD
            && matches!(state.0, State::None | State::Eq)
            && i + CHUNK <= len
            && dst.capacity() - dst.len() >= 2 * CHUNK
        {
            let chunk: &[u8; CHUNK] = src[i..i + CHUNK]
                .try_into()
                .expect("the slice is CHUNK bytes long");
            let masks = C::classify(chunk, &mut scratch);
            if chunk_step(masks, &mut state.0, &mut scratch, dst) {
                i += CHUNK;
                continue;
            }
        }
        match scalar(src, i, len.min(i + CHUNK), dst, &mut state.0) {
            Ok(next) => i = next,
            Err(end) => return end,
        }
    }
    (len, DecodeEnd::None)
}

/// The reference state machine over `src[i..stop]`. `Ok` with where it stopped, or
/// `Err` with the bytes consumed through an end sequence.
fn scalar(
    src: &[u8],
    mut i: usize,
    stop: usize,
    out: &mut Vec<u8>,
    state: &mut State,
) -> Result<usize, (usize, DecodeEnd)> {
    while i < stop {
        let c = src[i];
        i += 1;
        *state = match (*state, c) {
            (State::CrlfDotCr, b'\n') => {
                *state = State::Crlf;
                return Err((i, DecodeEnd::Article));
            }
            (State::CrlfEq, b'y') => {
                *state = State::None;
                return Err((i, DecodeEnd::Control));
            }
            (State::Eq | State::CrlfEq, c) => {
                out.push(c.wrapping_sub(106));
                if c == b'\r' {
                    State::Cr
                } else {
                    State::None
                }
            }
            (State::Cr, b'\n') => State::Crlf,
            (State::Crlf, b'.') => State::CrlfDot,
            (State::Crlf | State::CrlfDot, b'=') => State::CrlfEq,
            (State::CrlfDot, b'\r') => State::CrlfDotCr,
            (_, b'\r') => State::Cr,
            (_, b'\n') => State::None,
            (_, b'=') => State::Eq,
            (_, c) => {
                out.push(c.wrapping_sub(42));
                State::None
            }
        };
    }
    Ok(i)
}

/// Decodes one classified chunk into `out`, or returns false, changing nothing, when the
/// state machine must read it: an `=` escapes an `=` or a `\r`, a `.` or `=` follows a
/// line break, or the chunk ends on a line break. The caller guarantees `state` is
/// [`State::None`] or [`State::Eq`] and `out` has `2 * CHUNK` bytes of spare capacity.
#[inline(always)]
fn chunk_step(
    m: Masks,
    state: &mut State,
    minus42: &mut [u8; 2 * CHUNK],
    out: &mut Vec<u8>,
) -> bool {
    let pending = u64::from(*state == State::Eq);
    if m.eq & ((m.eq << 1) | pending) != 0 {
        return false;
    }
    let escaped = (m.eq << 1) | pending;
    if escaped & m.cr != 0 {
        return false;
    }
    let cr = m.cr & !escaped;
    let lf = m.lf & !escaped;
    if (lf << 1) & (m.dot | m.eq) != 0 || (cr | lf) >> 63 != 0 {
        return false;
    }
    let mut e = escaped;
    while e != 0 {
        let at = e.trailing_zeros() as usize;
        minus42[at] = minus42[at].wrapping_sub(64);
        e &= e - 1;
    }
    let mut from = 0;
    let mut rest = m.eq | cr | lf;
    loop {
        let to = if rest == 0 {
            CHUNK
        } else {
            rest.trailing_zeros() as usize
        };
        let kept = out.len() + (to - from);
        out.extend_from_slice(&minus42[from..from + CHUNK]);
        out.truncate(kept);
        if rest == 0 {
            break;
        }
        from = to + 1;
        rest &= rest - 1;
    }
    *state = if m.eq >> 63 != 0 {
        State::Eq
    } else {
        State::None
    };
    true
}
