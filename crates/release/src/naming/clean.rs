//! Title helpers and file-name cleaning shared by Sonarr and Radarr rules.
//!
//! Each function cites the C# it ports (`S-FNB` = Sonarr
//! `Organizer/FileNameBuilder.cs`, `R-FNB` = the Radarr file). The regexes
//! that use look-around in .NET are written as plain character scans here.

use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use super::ColonFormat;

/// `^(The|An|A) (.*?)((?: *\([^)]+\))*)$` (S-FNB:83).
static TITLE_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(The|An|A) (.*?)((?: *\([^)]+\))*)$").unwrap());

/// `\(\d{4}\)$` (S-FNB:85).
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(\d{4}\)$").unwrap());

/// `^(?:aux|com[1-9]|con|lpt[1-9]|nul|prn)\.` (S-FNB:87).
static RESERVED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:aux|com[1-9]|con|lpt[1-9]|nul|prn)\.").unwrap());

/// Characters removed by the first alternative of `ScenifyRemoveChars` when
/// they stand alone between two white-space characters. The pattern's `$` and
/// `^` are unescaped anchors in .NET, so those two characters are kept.
const SCENIFY_LONE: &[char] = &[
    ',', '<', '>', '/', '\\', ';', ':', '\'', '"', '|', '`', '’', '~', '!', '?', '@', '%', '*',
    '-', '_', '=',
];
/// Characters removed by the second alternative before a contraction or end.
const SCENIFY_TAIL: &[char] = &['\'', '`', '’', ':', '?', ','];
/// Brackets, always removed (third alternative).
const SCENIFY_BRACKETS: &[char] = &['(', ')', '[', ']', '{', '}'];

/// `BadCharacters` and `GoodCharacters` (S-FNB:115-116).
const BAD: [(char, &str); 8] = [
    ('\\', "+"),
    ('/', "+"),
    ('<', ""),
    ('>', ""),
    ('?', "!"),
    ('*', "-"),
    ('|', ""),
    ('"', ""),
];

/// The bad characters as strings, for the custom-colon validator.
pub(crate) const BAD_CHARS: [&str; 8] = ["\\", "/", "<", ">", "?", "*", "|", "\""];

/// .NET `string.IsNullOrWhiteSpace`.
pub(crate) fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// .NET `Encoding.UTF8.GetByteCount`.
pub(crate) fn byte_count(s: &str) -> i64 {
    s.len() as i64
}

/// .NET `string.Length` (UTF-16 code units).
pub(crate) fn utf16_len(s: &str) -> i64 {
    s.encode_utf16().count() as i64
}

/// `Fluent.Truncate(maxLength)`: keeps whole characters while the UTF-8 byte
/// count stays within `max` (Sonarr `Fluent.cs:77-108`).
pub(crate) fn truncate_bytes(s: &str, max: i64) -> String {
    if byte_count(s) <= max {
        return s.to_string();
    }
    let mut used = 0i64;
    let mut out = String::new();
    for c in s.chars() {
        let size = c.len_utf8() as i64;
        if used + size > max {
            break;
        }
        used += size;
        out.push(c);
    }
    out
}

/// Diacritical.Net `RemoveDiacritics`: decompose, drop combining marks,
/// recompose (so Hangul syllables survive), and fold the Latin letters that
/// have no decomposition.
pub(crate) fn remove_diacritics(s: &str) -> String {
    let stripped: String = s
        .nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .nfc()
        .collect();
    let mut out = String::with_capacity(stripped.len());
    for c in stripped.chars() {
        match c {
            'Æ' => out.push_str("AE"),
            'æ' => out.push_str("ae"),
            'Œ' => out.push_str("OE"),
            'œ' => out.push_str("oe"),
            'Ø' => out.push('O'),
            'ø' => out.push('o'),
            'ß' => out.push_str("ss"),
            'Đ' | 'Ð' => out.push('D'),
            'đ' | 'ð' => out.push('d'),
            'Ł' => out.push('L'),
            'ł' => out.push('l'),
            'Þ' => out.push_str("TH"),
            'þ' => out.push_str("th"),
            'ı' => out.push('i'),
            _ => out.push(c),
        }
    }
    out
}

/// `CleanTitle` (S-FNB:310-317): `&` to `and`, `/` to a space, the
/// `ScenifyRemoveChars` characters removed, diacritics removed.
pub fn clean_title(title: &str) -> String {
    let t = title.replace('&', "and").replace('/', " ");
    let chars: Vec<char> = t.chars().collect();
    let ws = |i: usize| chars.get(i).is_some_and(|c| c.is_whitespace());
    let mut out = String::with_capacity(t.len());
    for (i, &c) in chars.iter().enumerate() {
        let lone = i > 0 && ws(i - 1) && ws(i + 1) && SCENIFY_LONE.contains(&c);
        let tail = SCENIFY_TAIL.contains(&c) && tail_lookahead(&chars, i + 1);
        if lone || tail || SCENIFY_BRACKETS.contains(&c) {
            continue;
        }
        out.push(c);
    }
    remove_diacritics(&out)
}

/// `(?=(?:(?:s|m|t|ve|ll|d|re)\s)|\s|$)` at `j`, case-insensitive. .NET `$`
/// also matches before a final `\n`.
fn tail_lookahead(chars: &[char], j: usize) -> bool {
    let n = chars.len();
    if j == n || (j + 1 == n && chars[j] == '\n') {
        return true;
    }
    let ws = |i: usize| chars.get(i).is_some_and(|c| c.is_whitespace());
    if ws(j) {
        return true;
    }
    let low = |i: usize| chars.get(i).map(|c| c.to_ascii_lowercase());
    let one = matches!(low(j), Some('s' | 'm' | 't' | 'd')) && ws(j + 1);
    let two = matches!(
        (low(j), low(j + 1)),
        (Some('v'), Some('e')) | (Some('l'), Some('l')) | (Some('r'), Some('e'))
    ) && ws(j + 2);
    one || two
}

/// `TitleThe` (S-FNB:319-322): `The Flash (2010)` becomes `Flash, The (2010)`.
pub fn title_the(title: &str) -> String {
    TITLE_PREFIX.replace(title, "$2, $1$3").into_owned()
}

/// Radarr `TitleThe` (R-FNB:214-222): blank input gives `""`.
pub(crate) fn title_the_radarr(title: Option<&str>) -> String {
    match title {
        Some(t) if !blank(t) => title_the(t),
        _ => String::new(),
    }
}

/// `CleanTitleThe` (S-FNB:324-333).
pub fn clean_title_the(title: &str) -> String {
    match TITLE_PREFIX.captures(title) {
        Some(c) => format!(
            "{}, {}{}",
            clean_title(&c[2]).trim(),
            &c[1],
            clean_title(&c[3])
        ),
        None => clean_title(title),
    }
}

/// Radarr `CleanTitleThe` (R-FNB:224-238): blank input gives `""`.
pub(crate) fn clean_title_the_radarr(title: Option<&str>) -> String {
    match title {
        Some(t) if !blank(t) => clean_title_the(t),
        _ => String::new(),
    }
}

/// `TitleYear` (S-FNB:335-350).
pub fn title_year(title: &str, year: i64) -> String {
    if year == 0 || YEAR.is_match(title) {
        return title.to_string();
    }
    format!("{title} ({year})")
}

/// `CleanTitleTheYear` (S-FNB:352-369): no parentheses around the year.
pub fn clean_title_the_year(title: &str, year: i64) -> String {
    if year == 0 {
        return clean_title_the(title);
    }
    if let Some(m) = YEAR.find(title) {
        let before = title[..m.start()].trim();
        let digits = &m.as_str()[1..5];
        return format!("{} {}", clean_title_the(before), digits);
    }
    format!("{} {}", clean_title_the(title), year)
}

/// `TitleWithoutYear` (S-FNB:371-376).
pub fn title_without_year(title: &str) -> String {
    YEAR.replace(title, "").into_owned()
}

/// `TitleFirstCharacter` (S-FNB:378-393). The C# indexes past the end of a
/// short title; here an empty title gives `""` and a one-character title with
/// no letter gives `_`.
pub fn title_first_character(title: &str) -> String {
    let mut it = title.chars();
    let first = |c: char| -> String {
        let upper: String = c.to_uppercase().collect();
        remove_diacritics(&upper)
            .chars()
            .next()
            .map(String::from)
            .unwrap_or_default()
    };
    match it.next() {
        None => String::new(),
        Some(c) if c.is_alphanumeric() => first(c),
        Some(_) => match it.next() {
            Some(c) if c.is_alphanumeric() => first(c),
            _ => "_".to_string(),
        },
    }
}

/// `CleanFileName` (S-FNB:1173-1219, R-FNB:675-718).
pub fn clean_file_name(name: &str, replace_illegal: bool, colon: &ColonFormat) -> String {
    let mut r = if replace_illegal {
        match colon {
            ColonFormat::Smart => name.replace(": ", " - ").replace(':', "-"),
            ColonFormat::Delete => name.replace(':', ""),
            ColonFormat::Dash => name.replace(':', "-"),
            ColonFormat::SpaceDash => name.replace(':', " -"),
            ColonFormat::SpaceDashSpace => name.replace(':', " - "),
            ColonFormat::Custom(s) => name.replace(':', s),
        }
    } else {
        name.replace(':', "")
    };
    for (bad, good) in BAD {
        if r.contains(bad) {
            r = r.replace(bad, if replace_illegal { good } else { "" });
        }
    }
    r.trim_start_matches([' ', '.'])
        .trim_end_matches(' ')
        .to_string()
}

/// `CleanFileName(name)` with the default settings (replace on, Smart).
pub(crate) fn clean_file_name_default(name: &str) -> String {
    clean_file_name(name, true, &ColonFormat::Smart)
}

/// `([- ._])(\1)+` collapsed to one character (S-FNB:72, 216).
pub(crate) fn collapse_separators(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev: Option<char> = None;
    for c in s.chars() {
        if matches!(c, '-' | ' ' | '.' | '_') && prev == Some(c) {
            continue;
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// `[- ._]+$` removed (S-FNB:73, 217).
pub(crate) fn trim_trailing_separators(s: &str) -> &str {
    s.trim_end_matches(['-', ' ', '.', '_'])
}

/// `CleanFolderName` (S-FNB:400-405).
pub(crate) fn clean_folder_name(s: &str) -> String {
    collapse_separators(s).trim_matches([' ', '.']).to_string()
}

/// `ReplaceReservedDeviceNames` (S-FNB:1167-1171): `CON.x` becomes `CON_x`.
pub(crate) fn replace_reserved_device_names(s: &str) -> String {
    RESERVED
        .replace(s, |c: &regex::Captures| c[0].replace('.', "_"))
        .into_owned()
}
