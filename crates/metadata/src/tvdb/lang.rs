//! Language and country codes. moss is configured with BCP 47 tags (`en-US`)
//! and ISO 3166-1 alpha-2 countries; TVDB speaks ISO 639-2 (`eng`) and alpha-3
//! countries (`usa`). The tables cover the languages people actually use; an
//! unknown code passes through unchanged.

use moss_platform::languagecode::NAMED as LANGUAGES;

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
