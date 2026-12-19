//! The audio languages a release counts as.
//!
//! A release name often says no language at all. Sonarr and Radarr then take
//! the original language of the title, and the formats people share are
//! written for that. The rule, in order:
//!
//! 1. The languages the indexer gives for the release, else the ones its name
//!    says.
//! 2. `MULTi` in the name adds the languages that the administrator set for
//!    such releases of the indexer.
//! 3. With none so far: the original language of the title.
//! 4. The word `original` in the name, and a German release with `DL` or `ML`,
//!    add the original language.
//!
//! A title with no known original language adds nothing. A release that then
//! has no language still meets the condition [`ORIGINAL`]: else "not the
//! original language" would refuse every plain release of such a title.

use super::format::Candidate;

/// The value of a language condition that means the original language of the
/// title, whatever it is.
pub const ORIGINAL: &str = "Original";

fn add<'a>(out: &mut Vec<&'a str>, language: &'a str) {
    if !out.iter().any(|l| l.eq_ignore_ascii_case(language)) {
        out.push(language);
    }
}

/// The languages `release` counts as for a title with this original language.
pub fn languages_of<'a>(release: &Candidate<'a>, original: Option<&'a str>) -> Vec<&'a str> {
    let parsed = release.parsed;
    let mut out: Vec<&str> = Vec::new();
    let mut with_original = false;
    if release.languages.is_empty() {
        for language in &parsed.languages {
            add(&mut out, language);
        }
        with_original = parsed.original_language;
    } else {
        for language in release.languages {
            add(&mut out, language);
        }
    }
    if parsed.multi {
        for language in release.multi_languages {
            if language.eq_ignore_ascii_case(ORIGINAL) {
                with_original = true;
            } else {
                add(&mut out, language);
            }
        }
    }
    if with_original || out.is_empty() {
        if let Some(original) = original {
            add(&mut out, original);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse, Compiled, Condition, CustomFormat, Kind, LANGUAGES};

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// What `name` counts as, with what the indexer gives and what `MULTi`
    /// means there.
    fn counted(name: &str, given: &[&str], multi: &[&str], original: Option<&str>) -> Vec<String> {
        let (parsed, given, multi) = (parse(name), strings(given), strings(multi));
        let release = Candidate {
            languages: &given,
            multi_languages: &multi,
            ..Candidate::named(name, &parsed)
        };
        strings(&languages_of(&release, original))
    }

    #[test]
    fn the_original_language_counts_when_nothing_else_is_known() {
        let plain = "The.Film.2021.1080p.BluRay.x264-GRP";
        let name = |middle: &str| format!("The.Film.2021.{middle}.1080p.BluRay.x264-GRP");
        for (name, given, multi, original, want) in [
            (
                plain.to_string(),
                &[][..],
                &[][..],
                Some("English"),
                &["English"][..],
            ),
            (plain.into(), &[], &[], Some("Swahili"), &["Swahili"]),
            (plain.into(), &[], &[], None, &[]),
            (name("FRENCH"), &[], &[], Some("English"), &["French"]),
            (
                name("French.German"),
                &[],
                &[],
                Some("Korean"),
                &["French", "German"],
            ),
            // What the indexer says comes before the name.
            (
                name("FRENCH"),
                &["Italian"],
                &[],
                Some("English"),
                &["Italian"],
            ),
            // `MULTi` says something only when the indexer's setting does.
            (name("MULTi"), &[], &[], Some("English"), &["English"]),
            (name("FRENCH.MULTi"), &[], &[], Some("English"), &["French"]),
            (
                name("MULTi"),
                &[],
                &["French", "Original"],
                Some("Korean"),
                &["French", "Korean"],
            ),
            (
                name("GERMAN.MULTi"),
                &[],
                &["English"],
                Some("Korean"),
                &["German", "English"],
            ),
            (
                name("MULTi"),
                &["Italian"],
                &["English"],
                None,
                &["Italian", "English"],
            ),
            (name("MULTi"), &[], &["Original"], None, &[]),
            (plain.into(), &[], &["French"], Some("Korean"), &["Korean"]),
            // The words for "and the original".
            (
                name("ITA.Original"),
                &[],
                &[],
                Some("Korean"),
                &["Italian", "Korean"],
            ),
            (
                name("German.DL"),
                &[],
                &[],
                Some("Korean"),
                &["German", "Korean"],
            ),
            (
                name("German.ML"),
                &[],
                &[],
                Some("Korean"),
                &["German", "English", "Korean"],
            ),
            (name("German.DL"), &[], &[], None, &["German"]),
            (name("French.DL"), &[], &[], Some("Korean"), &["French"]),
            (
                "The.Film.2021.German.1080p.WEB-DL.x264-GRP".into(),
                &[],
                &[],
                Some("Korean"),
                &["German"],
            ),
            // A language in the title is no language of the release.
            (
                "The.French.Dispatch.2021.1080p.BluRay.x264-GRP".into(),
                &[],
                &[],
                Some("English"),
                &["English"],
            ),
            (
                "The.Original.2021.1080p.BluRay.x264-GRP".into(),
                &[],
                &[],
                None,
                &[],
            ),
        ] {
            assert_eq!(counted(&name, given, multi, original), want, "{name}");
        }
    }

    #[test]
    fn the_condition_original_is_the_language_of_the_title() {
        let hit = |value: &str, negate: bool, name: &str, original: Option<&str>| {
            let format = CustomFormat {
                name: "F".into(),
                conditions: vec![Condition {
                    name: String::new(),
                    kind: Kind::Language {
                        value: value.into(),
                    },
                    negate,
                    required: false,
                }],
                include_in_name: false,
            };
            let parsed = parse(name);
            Compiled::new(&format)
                .unwrap()
                .matches(&Candidate::named(name, &parsed), original)
        };
        let (plain, french) = (
            "The.Film.2021.1080p.BluRay.x264-GRP",
            "The.Film.2021.FRENCH.1080p.BluRay.x264-GRP",
        );
        assert!(hit("original", false, plain, Some("Korean")));
        assert!(!hit("Original", false, french, Some("Korean")));
        assert!(hit("Original", false, french, Some("French")));
        assert!(hit("Original", true, french, Some("Korean")));
        // With no known original language: only a release that says none.
        assert!(hit("Original", false, plain, None));
        assert!(!hit("Original", true, plain, None));
        assert!(!hit("Original", false, french, None));
        assert!(hit("Original", true, french, None));
        // "Not English" is the case that was wrong: an English film says
        // nothing about its language.
        assert!(!hit("English", true, plain, Some("English")));
        assert!(hit("English", true, plain, Some("Korean")));
        // No language of the word list has the reserved name.
        assert!(!LANGUAGES.contains(&ORIGINAL));
    }
}
