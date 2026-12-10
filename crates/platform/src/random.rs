//! Random bytes, ids and codes from the OS source. A failed read means a
//! broken host, so every function panics instead of returning a zeroed
//! buffer.

/// `N` bytes from the OS source.
pub fn bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    fill(&mut out);
    out
}

/// A random UUID version 4, hyphenated lower-case hex.
pub fn uuid_v4() -> String {
    let mut b = bytes::<16>();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{}-{}-{}-{}-{}",
        hex::encode(&b[0..4]),
        hex::encode(&b[4..6]),
        hex::encode(&b[6..8]),
        hex::encode(&b[8..10]),
        hex::encode(&b[10..])
    )
}

/// `n` random bytes as lower-case hex (`2 * n` characters).
pub fn hex(n: usize) -> String {
    let mut out = vec![0u8; n];
    fill(&mut out);
    hex::encode(out)
}

/// `len` characters drawn uniformly from `alphabet`. A byte that would bias
/// the draw is rejected and drawn again.
///
/// # Panics
///
/// When `alphabet` is empty or longer than 256 symbols.
pub fn code(alphabet: &[u8], len: usize) -> String {
    assert!(
        (1..=256).contains(&alphabet.len()),
        "a code alphabet has 1 to 256 symbols"
    );
    let size = alphabet.len();
    let limit = 256 - 256 % size;
    let mut out = String::with_capacity(len);
    let mut pool = [0u8; 64];
    while out.len() < len {
        fill(&mut pool);
        for b in pool {
            let b = usize::from(b);
            if b < limit && out.len() < len {
                out.push(char::from(alphabet[b % size]));
            }
        }
    }
    out
}

fn fill(buf: &mut [u8]) {
    getrandom::getrandom(buf).expect("OS random source failed");
}

#[cfg(test)]
mod tests;
