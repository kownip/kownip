//! Splits a cleaned release name into tokens in one pass, and the small text
//! helpers the classifier uses.

/// The separators seen between the previous token and this one.
pub(crate) mod sep {
    pub const DOT: u8 = 1;
    pub const DASH: u8 = 2;
    pub const SPACE: u8 = 4;
    pub const UNDERSCORE: u8 = 8;
    pub const OPEN: u8 = 16;
    pub const CLOSE: u8 = 32;
    pub const OTHER: u8 = 64;
}

/// One run of text between separators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token<'a> {
    /// The text, a slice of the cleaned name.
    pub text: &'a str,
    /// Byte offset of `text` in the cleaned name.
    pub start: usize,
    /// The separators before this token (bits of [`sep`]).
    pub sep: u8,
    /// How many brackets are open around this token.
    pub depth: u8,
}

impl Token<'_> {
    /// Byte offset just past the token.
    pub fn end(&self) -> usize {
        self.start + self.text.len()
    }

    /// A dash with spaces around it came before the token (`Title - 05`).
    pub fn spaced_dash(&self) -> bool {
        self.sep & sep::DASH != 0 && self.sep & sep::SPACE != 0
    }

    /// A dash came before the token.
    pub fn dash(&self) -> bool {
        self.sep & sep::DASH != 0
    }
}

fn opens(c: char) -> bool {
    matches!(c, '[' | '(' | '{' | '【' | '「' | '『' | '（' | '［')
}

fn closes(c: char) -> bool {
    matches!(c, ']' | ')' | '}' | '】' | '」' | '』' | '）' | '］')
}

fn separator(c: char) -> Option<u8> {
    Some(match c {
        '.' => sep::DOT,
        '-' | '–' | '—' => sep::DASH,
        ' ' | '\t' | '\u{3000}' => sep::SPACE,
        '_' => sep::UNDERSCORE,
        ',' | ';' | '|' | '~' | '/' | '\\' | '!' | '?' | '"' | '*' | '<' | '>' | '=' | '#' => {
            sep::OTHER
        }
        c if c.is_control() => sep::OTHER,
        _ => return None,
    })
}

/// Splits `s` into tokens. Separators are not part of any token; brackets
/// are separators that also change the depth. A `+` stays inside a token
/// (`DD+5.1`, `Disney+`), and so does an apostrophe (`Director's`).
pub(crate) fn tokenize(s: &str) -> Vec<Token<'_>> {
    let mut out = Vec::with_capacity(24);
    let mut depth: u8 = 0;
    let mut seps: u8 = 0;
    let mut start: Option<usize> = None;
    let mut tok_depth = 0;
    let mut tok_sep = 0;
    for (i, c) in s.char_indices() {
        let class = if opens(c) {
            Some(sep::OPEN)
        } else if closes(c) {
            Some(sep::CLOSE)
        } else {
            separator(c)
        };
        match class {
            Some(bit) => {
                if let Some(st) = start.take() {
                    out.push(Token {
                        text: &s[st..i],
                        start: st,
                        sep: tok_sep,
                        depth: tok_depth,
                    });
                    seps = 0;
                }
                seps |= bit;
                if bit == sep::OPEN {
                    depth = depth.saturating_add(1);
                } else if bit == sep::CLOSE {
                    depth = depth.saturating_sub(1);
                }
            }
            None => {
                if start.is_none() {
                    start = Some(i);
                    tok_sep = seps;
                    tok_depth = depth;
                }
            }
        }
    }
    if let Some(st) = start {
        out.push(Token {
            text: &s[st..],
            start: st,
            sep: tok_sep,
            depth: tok_depth,
        });
    }
    out
}

/// A small stack buffer that holds the lower-case ASCII join of one to
/// three tokens, so compound words (`WEB-DL`, `DTS-HD.MA`, `H.264`) are
/// matched without allocating. Apostrophes are dropped (`Director's`).
pub(crate) struct Lower {
    buf: [u8; 40],
    len: usize,
}

impl Lower {
    /// Joins `parts` in lower case. `None` if the result is not ASCII or is
    /// too long to be a known word.
    pub fn join(parts: &[&str]) -> Option<Lower> {
        let mut l = Lower {
            buf: [0; 40],
            len: 0,
        };
        for p in parts {
            for b in p.bytes() {
                if b == b'\'' {
                    continue;
                }
                if !b.is_ascii() || l.len == l.buf.len() {
                    return None;
                }
                l.buf[l.len] = b.to_ascii_lowercase();
                l.len += 1;
            }
        }
        Some(l)
    }

    /// The joined text.
    pub fn as_str(&self) -> &str {
        // Only ASCII bytes are written.
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

/// The value of an all-digit ASCII string, if it fits in a `u32`.
pub(crate) fn digits(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 9 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}
