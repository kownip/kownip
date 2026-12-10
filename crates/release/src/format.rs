//! Custom formats: a named set of conditions on a release. A format that
//! matches a release adds its score (set per profile) to the release's score.
//!
//! The match rule: conditions are grouped by type. A group matches when no
//! required condition in it failed and at least one condition matched. The
//! format matches when every group matches. So: the same type means "or",
//! different types mean "and", `required` makes one condition mandatory
//! inside its type, and `negate` flips one condition's result first.

use std::collections::BTreeMap;
use std::fmt;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use super::quality::{Modifier, Source};
use super::{Episodes, Parsed};

/// The most conditions one format may hold.
pub const MAX_CONDITIONS: usize = 40;
/// The longest regular expression, in characters.
pub const MAX_PATTERN: usize = 500;

/// The most characters in the name of a condition.
pub const MAX_CONDITION_NAME: usize = 100;
/// The largest compiled regular expression, in bytes.
pub(super) const REGEX_BYTES: usize = 256 * 1024;

/// What kind of release an episode name describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseType {
    /// One episode.
    SingleEpisode,
    /// Two or more episodes of one season.
    MultiEpisode,
    /// A whole season, or several.
    SeasonPack,
}

impl ReleaseType {
    /// The type of the numbers in `e`. `None` for a name that is not an
    /// episode release (a film).
    pub fn of(e: &Episodes) -> Option<ReleaseType> {
        if e.full_season || (e.episodes.is_empty() && e.seasons.len() > 1) {
            Some(ReleaseType::SeasonPack)
        } else if e.episodes.len() > 1 || e.absolute.len() > 1 {
            Some(ReleaseType::MultiEpisode)
        } else if !e.episodes.is_empty() || !e.absolute.is_empty() || e.air_date.is_some() {
            Some(ReleaseType::SingleEpisode)
        } else {
            None
        }
    }
}

/// One test on a release.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Kind {
    /// A regular expression on the whole release name.
    Title {
        /// The expression. Case does not matter.
        pattern: String,
    },
    /// A regular expression on the release group.
    Group {
        /// The expression. Case does not matter.
        pattern: String,
    },
    /// A regular expression on the edition words.
    Edition {
        /// The expression. Case does not matter.
        pattern: String,
    },
    /// An audio language, for example `French`. Case does not matter.
    Language {
        /// The language name.
        value: String,
    },
    /// The source, by key (`web-dl`, `bluray`).
    Source {
        /// The source key.
        value: String,
    },
    /// The vertical resolution (`1080`).
    Resolution {
        /// The resolution.
        value: u16,
    },
    /// The quality modifier, by key (`remux`).
    Modifier {
        /// The modifier key.
        value: String,
    },
    /// The size in gigabytes. A release of unknown size does not match.
    Size {
        /// The smallest size that matches.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_gb: Option<f64>,
        /// The largest size that matches.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_gb: Option<f64>,
    },
    /// The year of the title. A name with no year does not match.
    Year {
        /// The first year that matches.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<u16>,
        /// The last year that matches.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u16>,
    },
    /// A flag the indexer set on the release (`freeleech`). Case does not matter.
    IndexerFlag {
        /// The flag.
        value: String,
    },
    /// The release type of an episode name.
    ReleaseType {
        /// The type.
        value: ReleaseType,
    },
}

impl Kind {
    /// The type name: conditions with the same name form one group.
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Title { .. } => "title",
            Kind::Group { .. } => "group",
            Kind::Edition { .. } => "edition",
            Kind::Language { .. } => "language",
            Kind::Source { .. } => "source",
            Kind::Resolution { .. } => "resolution",
            Kind::Modifier { .. } => "modifier",
            Kind::Size { .. } => "size",
            Kind::Year { .. } => "year",
            Kind::IndexerFlag { .. } => "indexer_flag",
            Kind::ReleaseType { .. } => "release_type",
        }
    }
}

/// One condition: a name, a test, whether its result is flipped, and whether
/// it is mandatory in its group.
///
/// (`deny_unknown_fields` cannot sit on a struct with a flattened field, so
/// [`Kind`] carries it: a stray field reaches `Kind` and is refused there.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    /// A name for the person who edits the format, such as "Dolby Vision".
    /// Empty means no name. It has no effect on a match.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The test.
    #[serde(flatten)]
    pub kind: Kind,
    /// Flip the result of the test.
    #[serde(default)]
    pub negate: bool,
    /// The group matches only if this condition matches.
    #[serde(default)]
    pub required: bool,
}

/// A custom format as the administrator writes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomFormat {
    /// The name people see. Unique among formats.
    pub name: String,
    /// The conditions. Never empty.
    pub conditions: Vec<Condition>,
    /// Put the name in a file name when a release matches (the `{Custom
    /// Formats}` token). Sonarr and Radarr call it "Include custom format when
    /// renaming".
    #[serde(default)]
    pub include_in_name: bool,
}

/// Why a format is not valid. `index` is the 0-based position of the
/// condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// The name is empty.
    EmptyName,
    /// There are no conditions.
    NoConditions,
    /// More than [`MAX_CONDITIONS`] conditions.
    TooManyConditions,
    /// A text value is empty.
    EmptyValue(usize),
    /// A regular expression is too long, does not compile, or is too large.
    BadPattern(usize, String),
    /// A source or modifier key is not known.
    UnknownKey(usize),
    /// A number is negative, not finite, or a range is upside down.
    BadRange(usize),
    /// A size or year condition has neither bound.
    NoBounds(usize),
    /// The name of a condition is longer than [`MAX_CONDITION_NAME`].
    NameTooLong(usize),
}

impl FormatError {
    /// A stable code, for the API.
    pub fn code(&self) -> &'static str {
        match self {
            FormatError::EmptyName => "empty_name",
            FormatError::NoConditions => "no_conditions",
            FormatError::TooManyConditions => "too_many_conditions",
            FormatError::EmptyValue(_) => "empty_value",
            FormatError::BadPattern(..) => "bad_pattern",
            FormatError::UnknownKey(_) => "unknown_key",
            FormatError::BadRange(_) => "bad_range",
            FormatError::NoBounds(_) => "no_bounds",
            FormatError::NameTooLong(_) => "name_too_long",
        }
    }

    /// The condition at fault, 0-based, when one is.
    pub fn index(&self) -> Option<usize> {
        match self {
            FormatError::EmptyValue(i)
            | FormatError::BadPattern(i, _)
            | FormatError::UnknownKey(i)
            | FormatError::BadRange(i)
            | FormatError::NoBounds(i)
            | FormatError::NameTooLong(i) => Some(*i),
            _ => None,
        }
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::EmptyName => f.write_str("The format needs a name."),
            FormatError::NoConditions => f.write_str("The format needs at least one condition."),
            FormatError::TooManyConditions => {
                write!(f, "A format may have at most {MAX_CONDITIONS} conditions.")
            }
            FormatError::EmptyValue(i) => write!(f, "Condition {} needs a value.", i + 1),
            FormatError::BadPattern(i, why) => {
                write!(
                    f,
                    "Condition {} has a pattern that is not valid: {why}",
                    i + 1
                )
            }
            FormatError::UnknownKey(i) => write!(f, "Condition {} names an unknown value.", i + 1),
            FormatError::BadRange(i) => write!(
                f,
                "Condition {} needs numbers of 0 or more, with the first not above the last.",
                i + 1
            ),
            FormatError::NoBounds(i) => {
                write!(
                    f,
                    "Condition {} needs at least a first or a last value.",
                    i + 1
                )
            }
            FormatError::NameTooLong(i) => write!(
                f,
                "Condition {} has a name of more than {MAX_CONDITION_NAME} characters.",
                i + 1
            ),
        }
    }
}

impl std::error::Error for FormatError {}

fn regex(pattern: &str, index: usize) -> Result<Regex, FormatError> {
    if pattern.trim().is_empty() {
        return Err(FormatError::EmptyValue(index));
    }
    if pattern.chars().count() > MAX_PATTERN {
        return Err(FormatError::BadPattern(
            index,
            format!("more than {MAX_PATTERN} characters"),
        ));
    }
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(REGEX_BYTES)
        .build()
        .map_err(|e| {
            // The first line names the problem; the rest repeats the pattern.
            let message = e.to_string();
            let short = message
                .lines()
                .last()
                .unwrap_or("not valid")
                .trim_start_matches("error: ")
                .to_string();
            FormatError::BadPattern(index, short)
        })
}

fn bound_ok(v: Option<f64>) -> bool {
    v.is_none_or(|v| v.is_finite() && v >= 0.0)
}

impl CustomFormat {
    /// Checks the format.
    pub fn validate(&self) -> Result<(), FormatError> {
        Compiled::new(self).map(|_| ())
    }
}

/// A test with its regular expression built.
#[derive(Debug, Clone)]
enum Test {
    Title(Regex),
    Group(Regex),
    Edition(Regex),
    Language(String),
    Source(Source),
    Resolution(u16),
    Modifier(Modifier),
    Size(Option<f64>, Option<f64>),
    Year(Option<u16>, Option<u16>),
    Flag(String),
    ReleaseType(ReleaseType),
}

#[derive(Debug, Clone)]
struct Rule {
    group: &'static str,
    test: Test,
    negate: bool,
    required: bool,
}

/// What the formats look at: one release as an indexer or a file shows it.
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    /// The release name as written.
    pub name: &'a str,
    /// The name, parsed.
    pub parsed: &'a Parsed,
    /// The size, when known.
    pub size_bytes: Option<u64>,
    /// Flags the indexer set.
    pub flags: &'a [String],
}

const BYTES_PER_GB: f64 = 1_073_741_824.0;

impl Test {
    fn holds(&self, c: &Candidate<'_>) -> bool {
        let p = c.parsed;
        match self {
            Test::Title(re) => re.is_match(c.name),
            Test::Group(re) => p.group.as_deref().is_some_and(|g| re.is_match(g)),
            Test::Edition(re) => p.edition.as_deref().is_some_and(|e| re.is_match(e)),
            Test::Language(l) => p.languages.iter().any(|x| x.eq_ignore_ascii_case(l)),
            Test::Source(s) => p.source == *s,
            Test::Resolution(r) => p.resolution == Some(*r),
            Test::Modifier(m) => p.modifier == *m,
            Test::Size(min, max) => c.size_bytes.is_some_and(|b| {
                let gb = b as f64 / BYTES_PER_GB;
                min.is_none_or(|m| gb >= m) && max.is_none_or(|m| gb <= m)
            }),
            Test::Year(min, max) => p
                .year
                .is_some_and(|y| min.is_none_or(|m| y >= m) && max.is_none_or(|m| y <= m)),
            Test::Flag(f) => c.flags.iter().any(|x| x.eq_ignore_ascii_case(f)),
            Test::ReleaseType(t) => ReleaseType::of(&p.episodes) == Some(*t),
        }
    }
}

/// A format ready to match: it is validated and its expressions are built.
#[derive(Debug, Clone)]
pub struct Compiled {
    rules: Vec<Rule>,
}

impl Compiled {
    /// Validates `format` and builds it.
    pub fn new(format: &CustomFormat) -> Result<Compiled, FormatError> {
        if format.name.trim().is_empty() {
            return Err(FormatError::EmptyName);
        }
        if format.conditions.is_empty() {
            return Err(FormatError::NoConditions);
        }
        if format.conditions.len() > MAX_CONDITIONS {
            return Err(FormatError::TooManyConditions);
        }
        let mut rules = Vec::with_capacity(format.conditions.len());
        for (i, c) in format.conditions.iter().enumerate() {
            if c.name.chars().count() > MAX_CONDITION_NAME {
                return Err(FormatError::NameTooLong(i));
            }
            let text = |v: &str| -> Result<String, FormatError> {
                if v.trim().is_empty() {
                    Err(FormatError::EmptyValue(i))
                } else {
                    Ok(v.trim().to_string())
                }
            };
            let test = match &c.kind {
                Kind::Title { pattern } => Test::Title(regex(pattern, i)?),
                Kind::Group { pattern } => Test::Group(regex(pattern, i)?),
                Kind::Edition { pattern } => Test::Edition(regex(pattern, i)?),
                Kind::Language { value } => Test::Language(text(value)?),
                Kind::Source { value } => {
                    Test::Source(Source::from_key(value).ok_or(FormatError::UnknownKey(i))?)
                }
                Kind::Resolution { value } => {
                    if *value == 0 {
                        return Err(FormatError::BadRange(i));
                    }
                    Test::Resolution(*value)
                }
                Kind::Modifier { value } => {
                    Test::Modifier(Modifier::from_key(value).ok_or(FormatError::UnknownKey(i))?)
                }
                Kind::Size { min_gb, max_gb } => {
                    if min_gb.is_none() && max_gb.is_none() {
                        return Err(FormatError::NoBounds(i));
                    }
                    if !bound_ok(*min_gb)
                        || !bound_ok(*max_gb)
                        || matches!((min_gb, max_gb), (Some(a), Some(b)) if a > b)
                    {
                        return Err(FormatError::BadRange(i));
                    }
                    Test::Size(*min_gb, *max_gb)
                }
                Kind::Year { min, max } => {
                    if min.is_none() && max.is_none() {
                        return Err(FormatError::NoBounds(i));
                    }
                    if matches!((min, max), (Some(a), Some(b)) if a > b) {
                        return Err(FormatError::BadRange(i));
                    }
                    Test::Year(*min, *max)
                }
                Kind::IndexerFlag { value } => Test::Flag(text(value)?),
                Kind::ReleaseType { value } => Test::ReleaseType(*value),
            };
            rules.push(Rule {
                group: c.kind.name(),
                test,
                negate: c.negate,
                required: c.required,
            });
        }
        Ok(Compiled { rules })
    }

    /// Whether the release matches: every type group matches.
    pub fn matches(&self, release: &Candidate<'_>) -> bool {
        // Per type: (a required condition failed, a condition matched).
        let mut groups: BTreeMap<&str, (bool, bool)> = BTreeMap::new();
        for rule in &self.rules {
            let hit = rule.test.holds(release) != rule.negate;
            let g = groups.entry(rule.group).or_default();
            if rule.required && !hit {
                g.0 = true;
            }
            if hit {
                g.1 = true;
            }
        }
        !groups.is_empty() && groups.values().all(|(failed, matched)| !failed && *matched)
    }
}

/// One score a profile gives to one format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatScore {
    /// The id of the custom format.
    pub format: String,
    /// The points. May be negative.
    pub score: i32,
}

/// The largest score of one format, in either direction.
pub const MAX_SCORE: i32 = 1_000_000;

/// Every stored format, built once, so many releases can be scored.
#[derive(Debug, Clone, Default)]
pub struct FormatSet {
    formats: Vec<(String, Compiled)>,
}

impl FormatSet {
    /// A set from `(id, format)` pairs. A format that is not valid is
    /// skipped: a stored row must not stop every search.
    pub fn new<'a>(formats: impl IntoIterator<Item = (&'a str, &'a CustomFormat)>) -> FormatSet {
        FormatSet {
            formats: formats
                .into_iter()
                .filter_map(|(id, f)| Compiled::new(f).ok().map(|c| (id.to_string(), c)))
                .collect(),
        }
    }

    /// The ids of the formats the release matches.
    pub fn matching(&self, release: &Candidate<'_>) -> Vec<&str> {
        self.formats
            .iter()
            .filter(|(_, c)| c.matches(release))
            .map(|(id, _)| id.as_str())
            .collect()
    }
}

/// The score of a release that matches `matched`, under `scores`: the sum of
/// the scores of the matched formats. A format with no score counts 0.
pub fn total_score(scores: &[FormatScore], matched: &[&str]) -> i32 {
    scores
        .iter()
        .filter(|s| matched.contains(&s.format.as_str()))
        .fold(0i32, |sum, s| sum.saturating_add(s.score))
}
