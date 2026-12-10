//! Language and country codes. moss is configured with BCP 47 tags (`en-US`)
//! and ISO 3166-1 alpha-2 countries; TVDB speaks ISO 639-2 (`eng`) and alpha-3
//! countries (`usa`). The tables cover the languages people actually use; an
//! unknown code passes through unchanged.

/// ISO 639-1, ISO 639-2 as TVDB writes it, and the English name.
const LANGUAGES: &[(&str, &str, &str)] = &[
    ("en", "eng", "English"),
    ("ja", "jpn", "Japanese"),
    ("de", "deu", "German"),
    ("fr", "fra", "French"),
    ("es", "spa", "Spanish"),
    ("it", "ita", "Italian"),
    ("pt", "por", "Portuguese"),
    ("ru", "rus", "Russian"),
    ("ko", "kor", "Korean"),
    ("zh", "zho", "Chinese"),
    ("nl", "nld", "Dutch"),
    ("sv", "swe", "Swedish"),
    ("da", "dan", "Danish"),
    ("no", "nor", "Norwegian"),
    ("fi", "fin", "Finnish"),
    ("pl", "pol", "Polish"),
    ("cs", "ces", "Czech"),
    ("hu", "hun", "Hungarian"),
    ("tr", "tur", "Turkish"),
    ("el", "ell", "Greek"),
    ("he", "heb", "Hebrew"),
    ("ar", "ara", "Arabic"),
    ("hi", "hin", "Hindi"),
    ("th", "tha", "Thai"),
    ("id", "ind", "Indonesian"),
    ("vi", "vie", "Vietnamese"),
    ("uk", "ukr", "Ukrainian"),
    ("ro", "ron", "Romanian"),
    ("bg", "bul", "Bulgarian"),
    ("hr", "hrv", "Croatian"),
    ("sk", "slk", "Slovak"),
    ("ca", "cat", "Catalan"),
];

/// ISO 3166-1 alpha-2 and the alpha-3 code TVDB uses for content ratings.
const COUNTRIES: &[(&str, &str)] = &[
    ("US", "usa"),
    ("GB", "gbr"),
    ("CA", "can"),
    ("AU", "aus"),
    ("NZ", "nzl"),
    ("IE", "irl"),
    ("DE", "deu"),
    ("FR", "fra"),
    ("ES", "esp"),
    ("IT", "ita"),
    ("NL", "nld"),
    ("SE", "swe"),
    ("NO", "nor"),
    ("DK", "dnk"),
    ("FI", "fin"),
    ("PL", "pol"),
    ("RU", "rus"),
    ("JP", "jpn"),
    ("KR", "kor"),
    ("CN", "chn"),
    ("IN", "ind"),
    ("BR", "bra"),
    ("MX", "mex"),
];

/// TVDB's language code for a configured language: `en-US` and `en` give
/// `eng`; a code TVDB already uses (`eng`) is kept; anything unknown or empty
/// gives `eng`.
pub fn code3(tag: &str) -> String {
    let primary = tag
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    if let Some((_, three, _)) = LANGUAGES.iter().find(|(two, _, _)| *two == primary) {
        return (*three).to_string();
    }
    if primary.len() == 3 {
        return primary;
    }
    "eng".to_string()
}

/// The two-letter code moss stores for a TVDB language (`jpn` gives `ja`); a
/// code the table does not know is returned as TVDB wrote it.
pub fn code2(code: &str) -> String {
    let code = code.to_lowercase();
    LANGUAGES
        .iter()
        .find(|(_, three, _)| *three == code)
        .map_or(code, |(two, _, _)| (*two).to_string())
}

/// The English name of a TVDB language code, when the table has it.
pub fn english_name(code: &str) -> Option<&'static str> {
    let code = code.to_lowercase();
    LANGUAGES
        .iter()
        .find(|(_, three, _)| *three == code)
        .map(|(_, _, name)| *name)
}

/// TVDB's country code for a configured ISO 3166-1 alpha-2 country; an
/// unknown country is lowercased as it is.
pub fn country3(region: &str) -> String {
    let region = region.trim();
    COUNTRIES
        .iter()
        .find(|(two, _)| two.eq_ignore_ascii_case(region))
        .map_or_else(|| region.to_lowercase(), |(_, three)| (*three).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_round_trip() {
        assert_eq!(code3("en-US"), "eng");
        assert_eq!(code3("ja"), "jpn");
        assert_eq!(code3("pt_BR"), "por");
        assert_eq!(code3("eng"), "eng");
        assert_eq!(code3(""), "eng");
        assert_eq!(code3("xx"), "eng");
        assert_eq!(code2("jpn"), "ja");
        assert_eq!(code2("pt"), "pt");
        assert_eq!(code2("zhtw"), "zhtw");
        assert_eq!(english_name("jpn"), Some("Japanese"));
        assert_eq!(english_name("zzz"), None);
    }

    #[test]
    fn countries_map_to_tvdb_codes() {
        assert_eq!(country3("US"), "usa");
        assert_eq!(country3("gb"), "gbr");
        assert_eq!(country3("XY"), "xy");
        assert_eq!(country3(""), "");
    }
}
