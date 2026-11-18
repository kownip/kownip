//! Normalizes track languages consistently for discovery and playback. Port of
//! `internal/platform/languagecode`, which wraps `golang.org/x/text/language`.
//!
//! Go's `language.Parse` resolves ISO 639-2/B and /T codes to their ISO 639-1
//! equivalent and applies x/text's table of legacy aliases. That table is
//! embedded here (generated from x/text v0.43.0), so single language codes
//! behave exactly as in Go. See `docs/rust-port-notes.md` for the cases it does
//! not cover.

mod table;

/// Folds ISO language aliases and ignores regional or script suffixes. Empty
/// and undetermined languages are not useful for track selection.
pub fn normalize(code: &str) -> String {
    let code = code.replace('_', "-");
    let mut code = code.trim().to_lowercase();
    if code.is_empty()
        || code == "und"
        || code == "zxx"
        || code.starts_with("und-")
        || code.starts_with("zxx-")
    {
        return String::new();
    }
    match parse_base(&code) {
        Some(base) => code = base,
        None => {
            if let Some(i) = code.find('-') {
                if i > 0 {
                    code.truncate(i);
                }
            }
        }
    }
    if code == "und" || code == "zxx" {
        return String::new();
    }
    code
}

/// The base language `language.Parse` would report, or `None` when Go's parse
/// fails (Go then strips the tag at its first hyphen).
fn parse_base(code: &str) -> Option<String> {
    let parts: Vec<&str> = code.split('-').collect();
    // Every subtag must be 1-8 alphanumerics, as BCP 47 requires.
    for part in &parts {
        if part.is_empty() || part.len() > 8 || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
    }
    // Grandfathered tags x/text recognizes. Only the one media files use.
    if code == "i-klingon" {
        return Some("tlh".to_string());
    }
    let first = parts[0];
    if first == "x" {
        // Private use: the base is undetermined.
        return Some("und".to_string());
    }
    if first == "i" {
        return None;
    }
    if !(first.len() == 2 || first.len() == 3) || !first.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    // An extended language subtag replaces the base, as x/text does for
    // "zh-yue" -> "yue" and "abc-def" -> "def".
    let mut base = first;
    if parts.len() >= 2 && parts[1].len() == 3 && parts[1].bytes().all(|b| b.is_ascii_alphabetic())
    {
        base = parts[1];
    }
    Some(map_base(base))
}

fn map_base(base: &str) -> String {
    match base.len() {
        2 => table::TWO_LETTER
            .iter()
            .find(|(code, _)| *code == base)
            .map(|(_, mapped)| (*mapped).to_string())
            .unwrap_or_else(|| base.to_string()),
        3 => table::THREE_LETTER
            .iter()
            .find(|(code, _)| *code == base)
            .map(|(_, mapped)| (*mapped).to_string())
            .unwrap_or_else(|| base.to_string()),
        _ => base.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_common_codes() {
        for (input, want) in [
            ("eng", "en"),
            ("EN-us", "en"),
            ("jpn", "ja"),
            ("fre", "fr"),
            ("fra", "fr"),
            ("deu", "de"),
            ("nld", "nl"),
            ("und", ""),
            ("", ""),
        ] {
            assert_eq!(normalize(input), want, "{input:?}");
        }
    }

    #[test]
    fn normalize_matches_go_on_common_media_codes() {
        // Captured from Go's languagecode.Normalize with x/text v0.43.0.
        for (input, want) in [
            ("ger", "de"),
            ("dut", "nl"),
            ("zho", "zh"),
            ("chi", "zh"),
            ("por", "pt"),
            ("rus", "ru"),
            ("kor", "ko"),
            ("heb", "he"),
            ("iw", "he"),
            ("in", "id"),
            ("ji", "yi"),
            ("tl", "fil"),
            ("tgl", "fil"),
            ("sh", "sr"),
            ("mo", "ro"),
            ("jw", "jv"),
            ("sr-Latn", "sr"),
            ("zh-Hans", "zh"),
            ("pt-BR", "pt"),
            ("en-US-x-foo", "en"),
            ("deu-1996", "de"),
            ("fre-CA", "fr"),
            (" en ", "en"),
            ("EN_us", "en"),
            ("und-Latn", ""),
            ("zxx-x", ""),
            ("x-unknown", ""),
            ("i-klingon", "tlh"),
            ("english", "english"),
            ("xyz", "xyz"),
            ("abc-def", "def"),
            ("zh-yue", "yue"),
            ("-en", "-en"),
            ("en-", "en"),
            ("en--US", "en"),
        ] {
            assert_eq!(normalize(input), want, "{input:?}");
        }
    }
}
