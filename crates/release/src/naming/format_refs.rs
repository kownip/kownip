//! The custom formats that the naming config names: `{Custom Format:X}`,
//! `{Custom Formats:X,Y}` and `{Custom Formats:-X,Y}`. A pattern names a
//! format by its name, so a rename of the format rewrites the pattern
//! ([`Config::rename_format`]), and a save refuses a name that no format has.
//! Names match ignoring case, as format names are unique ignoring case.

use super::pattern::{simplify, Flavour, RADARR_TOKEN, SONARR_TOKEN};
use super::Config;

/// One format name in one naming pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatRef {
    /// The [`Config`] field of the pattern (`standard_episode`, `movie_file`...).
    pub field: &'static str,
    /// The format name as the pattern writes it.
    pub name: String,
}

/// Whether a token key names custom formats.
fn is_format_token(key: &str) -> bool {
    key == "customformat" || key == "customformats"
}

/// The names in a token modifier: `X`, `X,Y` or `-X,Y` (the `-` excludes).
fn split(modifier: &str) -> (bool, Vec<&str>) {
    let (exclude, list) = match modifier.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, modifier),
    };
    (
        exclude,
        list.split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .collect(),
    )
}

/// Whether a pattern can name `name`: the token grammar takes only letters
/// and digits (ASCII), spaces, `+` and `-`, a name that does not start with
/// `-` (that excludes) and does not end with a space or `-`. A comma
/// separates names.
pub fn nameable(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '+' || c == '-')
        && !name.starts_with(['-', ' '])
        && !name.ends_with([' ', '-'])
}

impl Config {
    fn patterns(&self) -> [(&'static str, &String, Flavour); 8] {
        [
            ("standard_episode", &self.standard_episode, Flavour::Sonarr),
            ("daily_episode", &self.daily_episode, Flavour::Sonarr),
            ("anime_episode", &self.anime_episode, Flavour::Sonarr),
            ("series_folder", &self.series_folder, Flavour::Sonarr),
            ("season_folder", &self.season_folder, Flavour::Sonarr),
            ("specials_folder", &self.specials_folder, Flavour::Sonarr),
            ("movie_file", &self.movie_file, Flavour::Radarr),
            ("movie_folder", &self.movie_folder, Flavour::Radarr),
        ]
    }

    fn patterns_mut(&mut self) -> [(&mut String, Flavour); 8] {
        [
            (&mut self.standard_episode, Flavour::Sonarr),
            (&mut self.daily_episode, Flavour::Sonarr),
            (&mut self.anime_episode, Flavour::Sonarr),
            (&mut self.series_folder, Flavour::Sonarr),
            (&mut self.season_folder, Flavour::Sonarr),
            (&mut self.specials_folder, Flavour::Sonarr),
            (&mut self.movie_file, Flavour::Radarr),
            (&mut self.movie_folder, Flavour::Radarr),
        ]
    }

    /// Every custom format name the patterns name, in pattern order.
    pub fn format_refs(&self) -> Vec<FormatRef> {
        let mut out = Vec::new();
        for (field, pattern, flavour) in self.patterns() {
            for (_, modifier) in modifiers(pattern, flavour) {
                for name in split(modifier).1 {
                    out.push(FormatRef {
                        field,
                        name: name.to_string(),
                    });
                }
            }
        }
        out
    }

    /// Whether a pattern names the format `name` (ignoring case).
    pub fn names_format(&self, name: &str) -> bool {
        self.format_refs()
            .iter()
            .any(|r| r.name.eq_ignore_ascii_case(name))
    }

    /// Rewrites every `old` (ignoring case) in a custom format modifier to
    /// `new`. Returns whether a pattern changed. The caller checks
    /// [`nameable`] for `new` first.
    pub fn rename_format(&mut self, old: &str, new: &str) -> bool {
        let mut changed = false;
        for (pattern, flavour) in self.patterns_mut() {
            let edits: Vec<(std::ops::Range<usize>, String)> = modifiers(pattern, flavour)
                .into_iter()
                .filter_map(|(range, modifier)| {
                    let (exclude, names) = split(modifier);
                    if !names.iter().any(|n| n.eq_ignore_ascii_case(old)) {
                        return None;
                    }
                    let names: Vec<&str> = names
                        .into_iter()
                        .map(|n| if n.eq_ignore_ascii_case(old) { new } else { n })
                        .collect();
                    let prefix = if exclude { "-" } else { "" };
                    Some((range, format!("{prefix}{}", names.join(","))))
                })
                .collect();
            for (range, text) in edits.into_iter().rev() {
                pattern.replace_range(range, &text);
                changed = true;
            }
        }
        changed
    }
}

/// The modifiers of the custom format tokens in `pattern`, with their byte
/// ranges.
fn modifiers(pattern: &str, flavour: Flavour) -> Vec<(std::ops::Range<usize>, &str)> {
    let regex = match flavour {
        Flavour::Sonarr => &*SONARR_TOKEN,
        Flavour::Radarr => &*RADARR_TOKEN,
    };
    regex
        .captures_iter(pattern)
        .filter(|c| {
            c.name("token")
                .is_some_and(|t| is_format_token(&simplify(t.as_str())))
        })
        .filter_map(|c| c.name("custom"))
        .map(|m| (m.range(), m.as_str()))
        .collect()
}
