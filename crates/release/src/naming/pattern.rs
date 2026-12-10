//! The token grammar and the per-token rendering steps shared by both
//! flavours (S-FNB:49, 850-927 and R-FNB:41, 562-611).
//!
//! .NET regexes with look-around are rewritten: the modifier's `(?<![- ])`
//! becomes "last character not `-` or space", and the multi-episode patterns'
//! `(?<=})`/`(?={)` separators are found by [`find_with_separators`].

use std::sync::LazyLock;

use regex::Regex;

use super::clean::{blank, clean_file_name, truncate_bytes, utf16_len};
use super::Config;

/// Which app's rules apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavour {
    /// Episode, series and season formats.
    Sonarr,
    /// Movie file and folder formats.
    Radarr,
}

/// Sonarr `TitleRegex` (S-FNB:49).
pub(crate) static SONARR_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?P<escaped>\{\{|\}\})",
        r"|\{(?P<prefix>[- ._\[(]*)",
        r"(?P<token>[a-z0-9]+(?:(?P<separator>[- ._]+)[a-z0-9]+)?)",
        r"(?::(?P<custom>[ ,a-z0-9+-]*[,a-z0-9+]))?",
        r"(?P<suffix>[- ._)\]]*)\}",
    ))
    .unwrap()
});

/// Radarr `TitleRegex` (R-FNB:41). .NET keeps the last `prefix` capture, which
/// is always the inner one, so the tag's own prefix gets a separate name.
pub(crate) static RADARR_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?P<tag>\{(?P<tagprefix>[-{ ._\[(]*)(?:imdb(?:id)?-|edition-))?",
        r"\{(?P<prefix>[-{ ._\[(]*)",
        r"(?P<token>[a-z0-9]+(?:(?P<separator>[- ._]+)[a-z0-9]+)?)",
        r"(?::(?P<custom>[ ,a-z0-9|+-]*[,a-z0-9|+]))?",
        r"(?P<suffix>[-} ._)\]]*)\}",
    ))
    .unwrap()
});

/// Core of `SeasonEpisodePatternRegex` without its separators (S-FNB:61).
pub(crate) static SEASON_EPISODE_CORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)s?\{season(?::0+)?\}(?P<es>[- ._]?[ex])(?P<ep>\{episode(?::0+)?\})").unwrap()
});

/// Core of `AbsoluteEpisodePatternRegex` (S-FNB:64) and `AbsoluteEpisodeRegex`.
pub(crate) static ABSOLUTE_CORE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\{absolute(?::0+)?\}").unwrap());

/// `EpisodeRegex` (S-FNB:52).
pub(crate) static EPISODE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\{episode(?::0+)?\}").unwrap());

/// `SeasonRegex` (S-FNB:55).
pub(crate) static SEASON_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\{season(?::0+)?\}").unwrap());

/// `AirDateRegex` (S-FNB:67).
pub(crate) static AIR_DATE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\{Air(\s|\W|_)Date\}").unwrap());

/// One token match, as `TokenMatch` holds it.
#[derive(Debug, Clone)]
pub(crate) struct Tok<'a> {
    pub tag: &'a str,
    pub prefix: &'a str,
    pub separator: &'a str,
    pub suffix: &'a str,
    /// The modifier; `None` when absent or blank.
    pub custom: Option<&'a str>,
    /// The token name simplified for lookup ([`simplify`]).
    pub key: String,
}

impl Tok<'_> {
    /// `TokenMatch.DefaultValue`: the default only for a bare token.
    pub fn default_value(&self, value: &str) -> String {
        if self.prefix.is_empty() && self.suffix.is_empty() {
            value.to_string()
        } else {
            String::new()
        }
    }
}

/// `FileNameBuilderTokenEqualityComparer`: drop `\s`, `_` and `\W`, lowercase.
pub(crate) fn simplify(token: &str) -> String {
    token
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// What a handler returns: `None` keeps the token text unchanged (Sonarr's
/// two-pass episode title); an unknown token must return `Some("")`.
pub(crate) type Resolve<'r> = dyn Fn(&Tok) -> Option<String> + 'r;

fn token_regex(flavour: Flavour) -> &'static Regex {
    match flavour {
        Flavour::Sonarr => &SONARR_TOKEN,
        Flavour::Radarr => &RADARR_TOKEN,
    }
}

/// `ReplaceTokens` (S-FNB:850-853, R-FNB:562-565). `escape` is Sonarr's
/// first pass: escapes stay and braces in values are doubled.
pub(crate) fn replace_tokens(
    pattern: &str,
    flavour: Flavour,
    cfg: &Config,
    escape: bool,
    resolve: &Resolve,
) -> String {
    token_regex(flavour)
        .replace_all(pattern, |c: &regex::Captures| {
            replace_token(c, cfg, escape, resolve)
        })
        .into_owned()
}

fn replace_token(c: &regex::Captures, cfg: &Config, escape: bool, resolve: &Resolve) -> String {
    let whole = c.get(0).map_or("", |m| m.as_str());
    if c.name("escaped").is_some() {
        return if escape {
            whole.to_string()
        } else if whole == "{{" {
            "{".to_string()
        } else {
            "}".to_string()
        };
    }
    let get = |n: &str| c.name(n).map_or("", |m| m.as_str());
    let token = get("token");
    let custom = c.name("custom").map(|m| m.as_str()).filter(|s| !blank(s));
    let tok = Tok {
        tag: get("tag"),
        prefix: get("prefix"),
        separator: get("separator"),
        suffix: get("suffix"),
        custom,
        key: simplify(token),
    };
    let Some(value) = resolve(&tok) else {
        return whole.to_string();
    };
    let mut value = value.trim().to_string();
    if token
        .chars()
        .all(|ch| !ch.is_alphabetic() || ch.is_lowercase())
    {
        value = value.to_lowercase();
    } else if token
        .chars()
        .all(|ch| !ch.is_alphabetic() || ch.is_uppercase())
    {
        value = value.to_uppercase();
    }
    if !blank(tok.separator) {
        value = value.replace(' ', tok.separator);
    }
    value = clean_file_name(&value, cfg.replace_illegal, &cfg.colon);
    if !blank(&value) {
        value = format!("{}{}{}{}", tok.tag, tok.prefix, value, tok.suffix);
    }
    if escape {
        value = value.replace('{', "{{").replace('}', "}}");
    }
    value
}

/// `GetMaxLengthFromFormatter`: `int.TryParse`, 0 when it fails.
pub(crate) fn max_len(modifier: Option<&str>) -> i64 {
    modifier
        .and_then(|m| m.trim().parse::<i32>().ok())
        .map_or(0, i64::from)
}

/// `Truncate(input, formatter)` (S-FNB:1221-1241): `:N` keeps the start,
/// `:-N` the end; the cut is by UTF-8 bytes and adds `{ellipsis}`.
pub(crate) fn truncate(input: &str, modifier: Option<&str>) -> String {
    if blank(input) {
        return String::new();
    }
    let max = max_len(modifier);
    if max == 0 || utf16_len(input) <= max.abs() {
        return input.to_string();
    }
    if max < 0 {
        let reversed: String = input.chars().rev().collect();
        let cut = truncate_bytes(&reversed, max.abs() - 3);
        let cut = cut.trim_end_matches([' ', '.']);
        let back: String = cut.chars().rev().collect();
        return format!("{{ellipsis}}{back}");
    }
    let cut = truncate_bytes(input, max - 3);
    format!("{}{{ellipsis}}", cut.trim_end_matches([' ', '.']))
}

/// `int.ToString(format)` for the formats a pattern can carry: none or `G`
/// (plain), `D<n>` (zero pad), `X<n>` (hex), `F<n>`/`N<n>` (fixed point) and
/// custom patterns of `0`, `#` and literal characters.
pub(crate) fn format_number(value: u32, format: Option<&str>) -> String {
    let Some(f) = format.filter(|f| !f.is_empty()) else {
        return value.to_string();
    };
    let bytes = f.as_bytes();
    if bytes[0].is_ascii_alphabetic() && f.len() <= 3 && bytes[1..].iter().all(u8::is_ascii_digit) {
        let prec: Option<usize> = f[1..].parse().ok();
        match bytes[0] {
            b'D' | b'd' => return format!("{:0w$}", value, w = prec.unwrap_or(0)),
            b'G' | b'g' => return value.to_string(),
            b'X' => return format!("{:0w$X}", value, w = prec.unwrap_or(0)),
            b'x' => return format!("{:0w$x}", value, w = prec.unwrap_or(0)),
            b'F' | b'f' | b'N' | b'n' => {
                let p = prec.unwrap_or(2);
                let int = if matches!(bytes[0], b'N' | b'n') {
                    group_thousands(value)
                } else {
                    value.to_string()
                };
                return if p == 0 {
                    int
                } else {
                    format!("{int}.{}", "0".repeat(p))
                };
            }
            _ => {}
        }
    }
    custom_number(value, f)
}

fn group_thousands(value: u32) -> String {
    let s = value.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A .NET custom numeric format for a whole number: digits fill the `0` and
/// `#` placeholders of the integer part from the right, extra digits go to the
/// first placeholder; a `0` placeholder prints `0` when no digit is left.
fn custom_number(value: u32, format: &str) -> String {
    let (int_part, frac_part) = match format.find('.') {
        Some(i) => (&format[..i], Some(&format[i + 1..])),
        None => (format, None),
    };
    let placeholders: Vec<usize> = int_part
        .char_indices()
        .filter(|(_, c)| matches!(c, '0' | '#'))
        .map(|(i, _)| i)
        .collect();
    let digits: Vec<char> = if value == 0 {
        Vec::new()
    } else {
        value.to_string().chars().collect()
    };
    let first_zero = int_part
        .char_indices()
        .find(|(_, c)| *c == '0')
        .map(|(i, _)| i);
    let mut out = String::new();
    let count = placeholders.len();
    for (i, c) in int_part.char_indices() {
        let Some(slot) = placeholders.iter().position(|&p| p == i) else {
            out.push(c);
            continue;
        };
        // Digit index for this slot, counted from the right.
        let from_right = count - 1 - slot;
        if slot == 0 && digits.len() > count {
            let extra = digits.len() - count;
            out.extend(&digits[..=extra]);
            continue;
        }
        if from_right < digits.len() {
            out.push(digits[digits.len() - 1 - from_right]);
        } else if first_zero.is_some_and(|z| i >= z) {
            out.push('0');
        }
    }
    if count == 0 {
        out.push_str(&digits.iter().collect::<String>());
    }
    if let Some(frac) = frac_part {
        let zeros = frac.chars().filter(|c| *c == '0').count();
        if zeros > 0 {
            out.push('.');
            out.push_str(&"0".repeat(zeros));
        }
    }
    out
}

/// `ReplaceNumberToken` (S-FNB:974-983): `{episode:00}` with 6 gives `06`.
pub(crate) fn replace_number_token(token: &str, value: u32) -> String {
    let inner = token.trim_matches(['{', '}']);
    let mut split = inner.split(':');
    split.next();
    match split.next() {
        None => value.to_string(),
        Some(f) => format_number(value, Some(f)),
    }
}

/// One match of a multi-episode pattern: the core text, its capture ranges
/// and the separator (.NET's last `separator` capture: the text after the
/// match up to the next `{`, else the text before it after a `}`).
#[derive(Debug)]
pub(crate) struct SepMatch<'a> {
    pub core: regex::Captures<'a>,
    pub separator: &'a str,
}

fn is_sep(b: u8) -> bool {
    matches!(b, b'-' | b' ' | b'.' | b'_')
}

/// Finds `(?<separator>(?<=})[- ._]+?)?CORE(?<separator>[- ._]+?(?={))?`
/// matches the way the .NET scanner does.
pub(crate) fn find_with_separators<'a>(core: &Regex, text: &'a str) -> Vec<SepMatch<'a>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut pos = 0;
    while pos <= text.len() {
        let Some(c) = core.captures_at(text, pos) else {
            break;
        };
        let m = c.get(0).unwrap();
        let (start, end) = (m.start(), m.end());
        let mut r = start;
        while r > pos && is_sep(b[r - 1]) {
            r -= 1;
        }
        let leading = if r < start && r > 0 && b[r - 1] == b'}' {
            &text[r..start]
        } else {
            ""
        };
        let mut k = end;
        while k < b.len() && is_sep(b[k]) {
            k += 1;
        }
        let trailing = if k > end && k < b.len() && b[k] == b'{' {
            &text[end..k]
        } else {
            ""
        };
        let next = if trailing.is_empty() { end } else { k };
        out.push(SepMatch {
            core: c,
            separator: if trailing.is_empty() {
                leading
            } else {
                trailing
            },
        });
        pos = if next == start { next + 1 } else { next };
    }
    out
}

/// Per-segment cleanup after token replacement (S-FNB:216-219, R-FNB:147-150).
pub(crate) fn finish_segment(component: &str) -> String {
    use super::clean::{
        collapse_separators, replace_reserved_device_names, trim_trailing_separators,
    };
    let c = collapse_separators(component);
    let c = trim_trailing_separators(&c).replace("{ellipsis}", "...");
    replace_reserved_device_names(&c)
}

/// Splits a format on `\` and `/`, dropping empty entries.
pub(crate) fn split_segments(pattern: &str) -> Vec<&str> {
    pattern
        .split(['\\', '/'])
        .filter(|s| !s.is_empty())
        .collect()
}

/// All token matches of a format under a flavour, in order.
pub(crate) fn token_matches(pattern: &str, flavour: Flavour) -> Vec<regex::Captures<'_>> {
    token_regex(flavour).captures_iter(pattern).collect()
}
