//! Matches a search query against small in-memory lists of named entries
//! (settings and pages), for the in-app and admin searches. Port of
//! `internal/platform/registry`.
//!
//! Names and labels match by word prefix or with a typo; descriptions match the
//! same way but rank lower. Values are never searched.

use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// One searchable item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// "setting" or "page".
    pub kind: String,
    /// The dotted key, for example `admin.settings.search.online_per_minute`.
    pub name: String,
    /// The short title.
    pub label: String,
    /// The description.
    pub description: String,
    /// The page the entry lives on.
    pub page: String,
}

/// The field a [`Match`] reports.
pub const FIELD_LABEL: &str = "label";
/// The field a [`Match`] reports.
pub const FIELD_NAME: &str = "name";
/// The field a [`Match`] reports.
pub const FIELD_DESCRIPTION: &str = "description";

/// One entry the query matched. Lower `score` is better.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// The entry.
    pub entry: Entry,
    /// The rank; lower is better.
    pub score: i32,
    /// [`FIELD_LABEL`], [`FIELD_NAME`] or [`FIELD_DESCRIPTION`].
    pub matched: &'static str,
    /// Whether the match needed a typo.
    pub typo: bool,
}

/// Returns the entries every query word matches, best first: label or name
/// before description, exact prefixes before typos, then by label.
pub fn search(entries: &[Entry], query: &str) -> Vec<Match> {
    let tokens = words(query);
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for entry in entries {
        let mut label = words(&entry.label);
        label.extend(words(&entry.name.replace('_', " ")));
        if let Some(typo) = all_match(&tokens, &label) {
            let matched = matched_title(&tokens, entry);
            out.push(Match {
                entry: entry.clone(),
                score: score(0, typo),
                matched,
                typo,
            });
            continue;
        }
        let mut with_description = label.clone();
        with_description.extend(words(&entry.description));
        if let Some(typo) = all_match(&tokens, &with_description) {
            out.push(Match {
                entry: entry.clone(),
                score: score(2, typo),
                matched: FIELD_DESCRIPTION,
                typo,
            });
        }
    }
    out.sort_by(|a, b| {
        a.score
            .cmp(&b.score)
            .then_with(|| a.entry.label.cmp(&b.entry.label))
            .then_with(|| a.entry.name.cmp(&b.entry.name))
    });
    out
}

fn score(base: i32, typo: bool) -> i32 {
    if typo {
        base + 1
    } else {
        base
    }
}

fn matched_title(tokens: &[String], entry: &Entry) -> &'static str {
    if all_match(tokens, &words(&entry.label)).is_some() {
        return FIELD_LABEL;
    }
    FIELD_NAME
}

/// Whether every token matches some word, and whether any needed a typo.
fn all_match(tokens: &[String], ws: &[String]) -> Option<bool> {
    let mut typo = false;
    for token in tokens {
        let mut exact = false;
        let mut fuzzy = false;
        for w in ws {
            if w.starts_with(token.as_str()) {
                exact = true;
                break;
            }
            if !fuzzy && typo_match(token, w) {
                fuzzy = true;
            }
        }
        if !exact && !fuzzy {
            return None;
        }
        if !exact {
            typo = true;
        }
    }
    Some(typo)
}

/// Whether `t` is within the allowed edit distance of `w` or of `w`'s prefix of
/// `t`'s length: none below 4 runes, 1 up to 7, 2 from 8. Words of fewer than 5
/// runes never take a typo, so "usres" finds "users" but not "uses".
fn typo_match(t: &str, w: &str) -> bool {
    let tr: Vec<char> = t.chars().collect();
    let wr: Vec<char> = w.chars().collect();
    if wr.len() < 5 {
        return false;
    }
    let allowed = match tr.len() {
        n if n >= 8 => 2,
        n if n >= 4 => 1,
        _ => 0,
    };
    if allowed == 0 {
        return false;
    }
    if distance(&tr, &wr) <= allowed {
        return true;
    }
    if wr.len() > tr.len() {
        return distance(&tr, &wr[..tr.len()]) <= allowed;
    }
    false
}

/// The optimal string alignment distance (Levenshtein plus adjacent
/// transpositions).
fn distance(a: &[char], b: &[char]) -> usize {
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// Folds `s` (case, accents) and splits it on everything that is not a letter
/// or digit.
fn words(s: &str) -> Vec<String> {
    let mut out = String::new();
    for c in s.nfd() {
        if is_combining_mark(c) || c == '\'' {
            continue;
        }
        if c.is_alphabetic() || c.is_numeric() {
            // Go folds with unicode.ToLower, one rune at a time; take the first
            // char of Rust's full lowercase mapping, which is the same simple
            // mapping for every character a registry name uses.
            out.push(c.to_lowercase().next().unwrap_or(c));
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().map(str::to_string).collect()
}

/// Sorts matches by their stable order, exposed for callers that merge lists.
pub fn sort_matches(matches: &mut [Match]) {
    matches.sort_by(|a, b| {
        a.score
            .cmp(&b.score)
            .then_with(|| a.entry.label.cmp(&b.entry.label))
            .then_with(|| a.entry.name.cmp(&b.entry.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    fn entries() -> Vec<Entry> {
        vec![
            Entry {
                kind: "setting".into(),
                name: "admin.settings.transcode.max_streams".into(),
                label: "Transcoded viewers".into(),
                description: "Playback viewers admitted to transcoding; 0 means unlimited.".into(),
                page: "transcode".into(),
            },
            Entry {
                kind: "setting".into(),
                name: "admin.settings.jobs.concurrency".into(),
                label: "Jobs at once".into(),
                description: "Jobs of one kind (scan, metadata) that run at once.".into(),
                page: "jobs".into(),
            },
            Entry {
                kind: "page".into(),
                name: "admin.pages.users".into(),
                label: "Users".into(),
                description: "Accounts, passwords and administrators.".into(),
                page: "users".into(),
            },
            Entry {
                kind: "setting".into(),
                name: "admin.settings.server.log_level".into(),
                label: "Log level".into(),
                description: "The process log level.".into(),
                page: "server".into(),
            },
            Entry {
                kind: "setting".into(),
                name: "admin.settings.transcode.cache_bytes".into(),
                label: "Segment cache size".into(),
                description: "The finished-segment cache size in bytes; 0 uses vod's default."
                    .into(),
                page: "transcode".into(),
            },
        ]
    }

    fn names(matches: &[Match]) -> Vec<String> {
        matches.iter().map(|m| m.entry.name.clone()).collect()
    }

    #[test]
    fn search_matches_go() {
        let tests: &[(&str, &[&str])] = &[
            ("users", &["admin.pages.users"]),
            // too short for a typo, and not a prefix
            ("USR", &[]),
            // transposition; not "uses" in a description
            ("usres", &["admin.pages.users"]),
            // name and label prefix
            (
                "transcod",
                &[
                    "admin.settings.transcode.cache_bytes",
                    "admin.settings.transcode.max_streams",
                ],
            ),
            ("max streams", &["admin.settings.transcode.max_streams"]),
            // description only
            ("metadata", &["admin.settings.jobs.concurrency"]),
            // description with a typo
            ("passwrds", &["admin.pages.users"]),
            ("log", &["admin.settings.server.log_level"]),
            ("concurency", &["admin.settings.jobs.concurrency"]),
            ("", &[]),
        ];
        for (q, want) in tests {
            let got = names(&search(&entries(), q));
            let want: Vec<String> = want.iter().map(|s| (*s).to_string()).collect();
            assert_eq!(got, want, "search({q:?})");
        }

        // A label match ranks above a description match.
        let mut all = entries();
        all.push(Entry {
            kind: "page".into(),
            name: "admin.pages.jobs".into(),
            label: "Jobs".into(),
            description: "Scans and refreshes.".into(),
            page: "jobs".into(),
        });
        let ms = search(&all, "jobs");
        assert_eq!(ms.len(), 2);
        assert_eq!(ms[0].entry.name, "admin.pages.jobs");
        assert_eq!(ms[0].matched, FIELD_LABEL);

        let m = search(&entries(), "usres");
        assert!(m[0].typo);
        assert_eq!(m[0].score, 1);
    }

    #[test]
    fn ordering_is_stable_and_documented() {
        let mut ms = search(&entries(), "0");
        sort_matches(&mut ms);
        for pair in ms.windows(2) {
            let ord = pair[0]
                .score
                .cmp(&pair[1].score)
                .then_with(|| pair[0].entry.label.cmp(&pair[1].entry.label))
                .then_with(|| pair[0].entry.name.cmp(&pair[1].entry.name));
            assert_ne!(ord, Ordering::Greater);
        }
    }
}
