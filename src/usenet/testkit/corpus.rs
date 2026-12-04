// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/testkit/src/corpus.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use crate::usenet::yenc::crc32;

/// One logical file split into yEnc articles, as a provider would serve it.
#[derive(Debug, Clone)]
pub(crate) struct Corpus {
    /// The decoded file.
    pub(crate) data: Vec<u8>,
    pub(crate) articles: Vec<Article>,
}

#[derive(Debug, Clone)]
pub(crate) struct Article {
    /// Message-id without angle brackets, e.g. `bench-0000@loopback`.
    pub(crate) message_id: String,
    /// BODY response payload: dot-stuffed yEnc lines plus the `.\r\n` terminator.
    pub(crate) wire: Vec<u8>,
}

impl Corpus {
    /// Generates `article_count` articles of `article_size` bytes from `seed`.
    ///
    pub(crate) fn generate(seed: u64, article_count: usize, article_size: usize) -> Self {
        let mut data = vec![0u8; article_count * article_size];
        let mut state = seed;
        for chunk in data.chunks_mut(8) {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            chunk.copy_from_slice(&z.to_le_bytes()[..chunk.len()]);
        }

        let articles = data
            .chunks(article_size)
            .enumerate()
            .map(|(index, payload)| Article {
                message_id: format!("bench-{index:04}@loopback"),
                wire: wire_body(
                    "loopback.bin",
                    index,
                    article_count,
                    data.len(),
                    article_size,
                    payload,
                ),
            })
            .collect();

        Self { data, articles }
    }
}

/// Posts `data` as `name` in articles of `article_size` bytes, with message-ids
/// `<prefix>-<index>@loopback`.
#[must_use]
pub(crate) fn post(prefix: &str, name: &str, data: &[u8], article_size: usize) -> Vec<Article> {
    let total = data.len().div_ceil(article_size);
    data.chunks(article_size)
        .enumerate()
        .map(|(index, payload)| Article {
            message_id: format!("{prefix}-{index}@loopback"),
            wire: wire_body(name, index, total, data.len(), article_size, payload),
        })
        .collect()
}

fn wire_body(
    name: &str,
    index: usize,
    total: usize,
    file_size: usize,
    article_size: usize,
    payload: &[u8],
) -> Vec<u8> {
    let part = index + 1;
    let begin = index * article_size + 1;
    let end = begin + payload.len() - 1;
    let mut wire = format!(
        "=ybegin part={part} total={total} line=128 size={file_size} name={name}\r\n\
         =ypart begin={begin} end={end}\r\n"
    )
    .into_bytes();

    let encoded = encode(payload, 128);
    wire.reserve(encoded.len() + 128);
    let mut line_start = true;
    for &byte in &encoded {
        if line_start && byte == b'.' {
            wire.push(b'.');
        }
        wire.push(byte);
        line_start = byte == b'\n';
    }

    wire.extend_from_slice(
        format!(
            "\r\n=yend size={} part={part} pcrc32={:08x}\r\n.\r\n",
            payload.len(),
            crc32(0, payload)
        )
        .as_bytes(),
    );
    wire
}

/// yEnc lines of at most `line` encoded bytes, `\r\n` between them. Leading dots are
/// left for the caller to dot-stuff.
pub(crate) fn encode(data: &[u8], line: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 2);
    let mut column = 0;
    for (i, &byte) in data.iter().enumerate() {
        let c = byte.wrapping_add(42);
        let edge = column == 0 || i + 1 == data.len() || column + 1 >= line;
        if matches!(c, 0 | b'\n' | b'\r' | b'=') || (edge && matches!(c, b'\t' | b' ')) {
            out.extend_from_slice(&[b'=', c.wrapping_add(64)]);
            column += 2;
        } else {
            out.push(c);
            column += 1;
        }
        if column >= line && i + 1 < data.len() {
            out.extend_from_slice(b"\r\n");
            column = 0;
        }
    }
    out
}
