//! Candidate matching: making two spellings of one title compare equal.
//! Port of `internal/catalog/metadata/match.go`.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::{Candidate, Query};

fn fold_diacritics() -> &'static HashMap<char, &'static str> {
    static MAP: OnceLock<HashMap<char, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        let pairs: &[(char, &str)] = &[
            ('à', "a"),
            ('á', "a"),
            ('â', "a"),
            ('ã', "a"),
            ('ä', "a"),
            ('å', "a"),
            ('ā', "a"),
            ('ă', "a"),
            ('ą', "a"),
            ('ç', "c"),
            ('ć', "c"),
            ('č', "c"),
            ('ď', "d"),
            ('đ', "d"),
            ('è', "e"),
            ('é', "e"),
            ('ê', "e"),
            ('ë', "e"),
            ('ē', "e"),
            ('ė', "e"),
            ('ę', "e"),
            ('ě', "e"),
            ('ì', "i"),
            ('í', "i"),
            ('î', "i"),
            ('ï', "i"),
            ('ī', "i"),
            ('ı', "i"),
            ('ł', "l"),
            ('ľ', "l"),
            ('ñ', "n"),
            ('ń', "n"),
            ('ň', "n"),
            ('ò', "o"),
            ('ó', "o"),
            ('ô', "o"),
            ('õ', "o"),
            ('ö', "o"),
            ('ø', "o"),
            ('ō', "o"),
            ('ő', "o"),
            ('ř', "r"),
            ('ś', "s"),
            ('š', "s"),
            ('ş', "s"),
            ('ș', "s"),
            ('ť', "t"),
            ('ț', "t"),
            ('ù', "u"),
            ('ú', "u"),
            ('û', "u"),
            ('ü', "u"),
            ('ū', "u"),
            ('ů', "u"),
            ('ű', "u"),
            ('ý', "y"),
            ('ÿ', "y"),
            ('ź', "z"),
            ('ż', "z"),
            ('ž', "z"),
            ('ß', "ss"),
            ('æ', "ae"),
            ('œ', "oe"),
        ];
        pairs.iter().copied().collect()
    })
}

/// Makes titles comparable: case, accents, punctuation and `&` vs `and` must
/// not make two spellings of one title differ.
pub fn normalize_title(s: &str) -> String {
    let mut folded = String::with_capacity(s.len());
    for c in s.to_lowercase().chars() {
        match fold_diacritics().get(&c) {
            Some(replacement) => folded.push_str(replacement),
            None => folded.push(c),
        }
    }
    let folded = folded.replace('&', " and ");
    let mut out = String::with_capacity(folded.len());
    for c in folded.chars() {
        if c.is_alphabetic() || c.is_numeric() {
            out.push(c);
        } else if c == '\'' || c == '’' {
            // "Ocean's" must equal "Oceans", not "Ocean s".
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether two years agree, tolerating one year either way.
pub fn years_agree(a: i64, b: i64) -> bool {
    if a == 0 || b == 0 {
        return true;
    }
    (-1..=1).contains(&(a - b))
}

/// Picks the acceptable candidate for `q`, or `None`. Acceptable means equal
/// normalised titles and agreeing years. Among those: exact year, then
/// popularity, then the provider's order.
pub fn choose_candidate(q: &Query, cands: &[Candidate]) -> Option<Candidate> {
    let want = normalize_title(&q.title);
    if want.is_empty() {
        return None;
    }
    let mut ok: Vec<Candidate> = cands
        .iter()
        .filter(|c| {
            !c.external_id.is_empty()
                && normalize_title(&c.title) == want
                && years_agree(q.year, c.year)
        })
        .cloned()
        .collect();
    if ok.is_empty() {
        return None;
    }
    let exact = |c: &Candidate| q.year != 0 && c.year == q.year;
    // Stable, like sort.SliceStable: exact year first, then popularity.
    ok.sort_by(|a, b| match (exact(a), exact(b)) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => b
            .popularity
            .partial_cmp(&a.popularity)
            .unwrap_or(std::cmp::Ordering::Equal),
    });
    ok.into_iter().next()
}

/// Lowercases a title and drops a leading article. Private copy of
/// `moss_catalog::parse::sort_title`, which features may not import.
pub(super) fn sort_title(title: &str) -> String {
    let t = title.trim().to_lowercase();
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = t.strip_prefix(article) {
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    t
}
