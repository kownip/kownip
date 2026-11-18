//! Folding, parsing and snippeting. Port of
//! `internal/catalog/search/normalize.go`.
//!
//! Text is folded in moss, both when it is indexed and when it is queried, so
//! SQLite and Postgres see the same tokens and need no unaccent or collation
//! support of their own. Folding lowercases, strips diacritics (NFD, then drop
//! the combining marks), deletes apostrophes so "Ocean's" is one word, and
//! turns every other non-letter, non-digit rune into a separator.

use regex::Regex;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

use super::categories::CATEGORY_RANGES;

/// Go's general category of `c`: 0 separator, 1 `Mn`, 2 letter, 3 `Nd`.
/// See [`super::categories`] for why the table is Go's own.
pub(crate) fn category(c: char) -> u8 {
    let cp = c as u32;
    let ranges = CATEGORY_RANGES;
    let mut low = 0usize;
    let mut high = ranges.len();
    while low < high {
        let mid = (low + high) / 2;
        let (start, end, category) = ranges[mid];
        if cp < start {
            high = mid;
        } else if cp > end {
            low = mid + 1;
        } else {
            return category;
        }
    }
    0
}

/// Whether `c` is Go's `unicode.Mn`. Go drops only `Mn`; the broader
/// "combining mark" predicate would also drop `Mc` and `Me`, which Go turns
/// into a separator.
pub(crate) fn is_mn(c: char) -> bool {
    category(c) == 1
}

/// Go's `unicode.IsLetter`: `Lu`, `Ll`, `Lt`, `Lm` or `Lo`.
pub(crate) fn is_letter(c: char) -> bool {
    category(c) == 2
}

/// Go's `unicode.IsDigit`: `Nd` only.
pub(crate) fn is_digit(c: char) -> bool {
    category(c) == 3
}

/// Go's `unicode.ToLower`, the simple mapping: the first char of Rust's full
/// lowercase mapping. The two differ only for U+0130, where Go's simple
/// mapping is `i` and Rust's full one is `i` plus a combining dot.
fn simple_lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Returns `s` lowercased, without diacritics, with apostrophes removed and
/// every run of other separators collapsed into one space.
pub fn fold(s: &str) -> String {
    let mut b = String::with_capacity(s.len());
    let mut space = true; // drop leading separators
    for r in s.nfd() {
        if is_mn(r) {
            continue;
        }
        if is_apostrophe(r) {
            continue;
        }
        if is_letter(r) || is_digit(r) {
            b.push(simple_lower(r));
            space = false;
        } else if !space {
            b.push(' ');
            space = true;
        }
    }
    b.trim_end_matches(' ').to_string()
}

/// The apostrophes folding deletes.
pub fn is_apostrophe(r: char) -> bool {
    r == '\'' || r == '\u{2019}' || r == '\u{02BC}' || r == '`'
}

/// Splits folded text into its words.
pub fn words(folded: &str) -> Vec<String> {
    folded.split_whitespace().map(str::to_string).collect()
}

/// Folds each whitespace-separated word of `s` on its own and drops the
/// separators inside it, so "Spider-Man" gives "spiderman" and "WALL·E" gives
/// "walle". Words that had no inner separator are left out, since `fold`
/// already yields them.
pub fn joined_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    for w in s.split_whitespace() {
        let f = fold(w);
        if !f.contains(' ') {
            continue;
        }
        out.push(f.replace(' ', ""));
    }
    out
}

/// Folded text without any separator: "spider man" -> "spiderman".
pub fn compact(folded: &str) -> String {
    folded.replace(' ', "")
}

/// What a title contributes to the full-text index: its folded words plus the
/// separator-free variant of each hyphenated or dotted word.
pub fn title_text(title: &str) -> String {
    let f = fold(title);
    let joined = joined_words(title);
    if joined.is_empty() {
        return f;
    }
    format!("{f} {}", joined.join(" "))
}

/// A user query reduced to what the engines need. Raw input never reaches
/// `MATCH` or `to_tsquery`: only [`ParsedQuery::tokens`] do, and they hold
/// nothing but letters and digits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedQuery {
    /// The whole query folded, SxxEyy removed.
    pub folded: String,
    /// `folded` without separators.
    pub compact: String,
    /// Words of `folded`, each matched as a prefix.
    pub tokens: Vec<String>,
    /// A 4-digit token between 1880 and 2100, as a ranking hint; 0 = none.
    pub year: i64,
    /// From SxxEyy; 0 = none.
    pub season: i64,
    /// From SxxEyy; 0 = none.
    pub episode: i64,
    /// Whether the query carried an SxxEyy.
    pub has_sxe: bool,
}

impl ParsedQuery {
    /// Whether the query has nothing to match on.
    pub fn empty(&self) -> bool {
        self.tokens.is_empty() && !self.has_sxe
    }
}

/// Go's `(?i)\bs(\d{1,2})\s?e(\d{1,4})\b`. `[0-9]` and `[ \t\n\f\r]` are
/// spelled out because Rust's `\d`/`\s` are Unicode classes where Go's are
/// ASCII.
// The pattern is a literal, so `Regex::new` cannot fail here; a typo fails the
// folding and query tests immediately.
fn sxe_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\bs([0-9]{1,2})[ \t\n\f\r]?e([0-9]{1,4})\b").expect("search: SxxEyy regex")
    })
}

/// Parses a raw query.
pub fn parse_query(raw: &str) -> ParsedQuery {
    let mut p = ParsedQuery::default();
    let mut rest = raw;
    if let Some(m) = sxe_re().captures(raw) {
        // Cannot fail: group 0 is the whole match.
        let whole = m.get(0).expect("whole match");
        p.season = m
            .get(1)
            .and_then(|s| s.as_str().parse::<i64>().ok())
            .unwrap_or(0);
        p.episode = m
            .get(2)
            .and_then(|s| s.as_str().parse::<i64>().ok())
            .unwrap_or(0);
        p.has_sxe = true;
        rest = &raw[..whole.start()];
        let tail = &raw[whole.end()..];
        p.folded = fold(&format!("{rest} {tail}"));
    } else {
        p.folded = fold(rest);
    }
    p.compact = compact(&p.folded);
    p.tokens = words(&p.folded);
    for t in &p.tokens {
        // Go compares the byte length, as strconv.Atoi bounds the digits.
        if t.len() != 4 {
            continue;
        }
        if let Ok(y) = t.parse::<i64>() {
            if (1880..=2100).contains(&y) {
                p.year = y;
                break;
            }
        }
    }
    p
}

/// Quotes the LIKE metacharacters so they match literally. Folded text has no
/// `%` or `_`, but the escape keeps the pattern safe regardless.
pub fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\\' || c == '%' || c == '_' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_match_go() {
        assert_eq!(category('a'), 2);
        assert_eq!(category('A'), 2);
        assert_eq!(category('9'), 3);
        assert_eq!(category('\u{0301}'), 1); // combining acute
        assert_eq!(category(' '), 0);
        assert_eq!(category('!'), 0);
        assert_eq!(category('\u{4E00}'), 2); // 一
        assert_eq!(category('\u{0558}'), 0); // assigned after Go's tables
    }

    #[test]
    fn fold() {
        let tests: &[(&str, &str)] = &[
            ("Amélie", "amelie"),
            ("  Spider-Man: Far From Home ", "spider man far from home"),
            ("Ocean's Eleven", "oceans eleven"),
            ("Ocean\u{2019}s Eleven", "oceans eleven"),
            ("WALL·E", "wall e"),
            (
                "Pokémon: Mewtwo Strikes Back",
                "pokemon mewtwo strikes back",
            ),
            ("ÆON FLUX", "æon flux"), // no transliteration in v1
            ("S.H.I.E.L.D.", "s h i e l d"),
            ("千と千尋の神隠し", "千と千尋の神隠し"),
            ("!!!", ""),
            ("", ""),
        ];
        for (input, want) in tests {
            assert_eq!(super::fold(input), *want, "fold({input:?})");
        }
    }

    #[test]
    fn title_text() {
        let tests: &[(&str, &str)] = &[
            (
                "Spider-Man: Far From Home",
                "spider man far from home spiderman",
            ),
            ("WALL·E", "wall e walle"),
            ("Agents of S.H.I.E.L.D.", "agents of s h i e l d shield"),
            ("Dune", "dune"),
        ];
        for (input, want) in tests {
            assert_eq!(super::title_text(input), *want, "titleText({input:?})");
        }
    }

    #[test]
    fn parse_query() {
        let tests: Vec<(&str, ParsedQuery)> = vec![
            (
                "Bat",
                ParsedQuery {
                    folded: "bat".into(),
                    compact: "bat".into(),
                    tokens: vec!["bat".into()],
                    ..ParsedQuery::default()
                },
            ),
            (
                "spider man",
                ParsedQuery {
                    folded: "spider man".into(),
                    compact: "spiderman".into(),
                    tokens: vec!["spider".into(), "man".into()],
                    ..ParsedQuery::default()
                },
            ),
            (
                "dune 2021",
                ParsedQuery {
                    folded: "dune 2021".into(),
                    compact: "dune2021".into(),
                    tokens: vec!["dune".into(), "2021".into()],
                    year: 2021,
                    ..ParsedQuery::default()
                },
            ),
            (
                "1917",
                ParsedQuery {
                    folded: "1917".into(),
                    compact: "1917".into(),
                    tokens: vec!["1917".into()],
                    year: 1917,
                    ..ParsedQuery::default()
                },
            ),
            (
                "Breaking Bad S01E02",
                ParsedQuery {
                    folded: "breaking bad".into(),
                    compact: "breakingbad".into(),
                    tokens: vec!["breaking".into(), "bad".into()],
                    season: 1,
                    episode: 2,
                    has_sxe: true,
                    ..ParsedQuery::default()
                },
            ),
            (
                "s1 e10",
                ParsedQuery {
                    season: 1,
                    episode: 10,
                    has_sxe: true,
                    ..ParsedQuery::default()
                },
            ),
            (
                "\"bat\" OR * {title}: NEAR(",
                ParsedQuery {
                    folded: "bat or title near".into(),
                    compact: "batortitlenear".into(),
                    tokens: vec!["bat".into(), "or".into(), "title".into(), "near".into()],
                    ..ParsedQuery::default()
                },
            ),
        ];
        for (input, want) in tests {
            assert_eq!(super::parse_query(input), want, "parseQuery({input:?})");
        }
    }
}
