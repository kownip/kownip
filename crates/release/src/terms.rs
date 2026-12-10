//! Release profiles: terms that a release name must contain or must not
//! contain. They filter; they never score (custom formats score).
//!
//! A term is plain text (found anywhere in the name, case does not matter) or
//! `/pattern/` with an optional `i` flag (an expression; case never matters).
//! Expressions use the `regex` crate: no look-around, no back-references, and
//! time linear in the name.

use std::fmt;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use super::format::{MAX_PATTERN, REGEX_BYTES};

/// The most terms one list (required or ignored) may hold.
pub const MAX_TERMS: usize = 100;

/// A release profile as stored: a switch and two lists of terms.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseProfile {
    /// The name people see.
    pub name: String,
    /// Whether the profile is used. A profile that is off is skipped.
    pub enabled: bool,
    /// At least one of these must be in the name. An empty list asks nothing.
    #[serde(default)]
    pub required: Vec<String>,
    /// None of these may be in the name.
    #[serde(default)]
    pub ignored: Vec<String>,
}

/// Why a release profile is not valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermError {
    /// The name is empty.
    EmptyName,
    /// A list has more than [`MAX_TERMS`] terms.
    TooManyTerms,
    /// A term is empty (the list name and the place in it).
    EmptyTerm(&'static str, usize),
    /// An expression is longer than [`MAX_PATTERN`] or does not build.
    BadPattern(&'static str, usize, String),
    /// A flag after the closing `/` is not `i`.
    UnknownFlag(&'static str, usize, char),
}

impl TermError {
    /// A stable code, for the API.
    pub fn code(&self) -> &'static str {
        match self {
            TermError::EmptyName => "empty_name",
            TermError::TooManyTerms => "too_many_terms",
            TermError::EmptyTerm(..) => "empty_term",
            TermError::BadPattern(..) => "bad_pattern",
            TermError::UnknownFlag(..) => "unknown_flag",
        }
    }
}

impl fmt::Display for TermError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TermError::EmptyName => f.write_str("The release profile needs a name."),
            TermError::TooManyTerms => write!(f, "A list holds at most {MAX_TERMS} terms."),
            TermError::EmptyTerm(list, i) => {
                write!(f, "Term {} of the {list} list is empty.", i + 1)
            }
            TermError::BadPattern(list, i, why) => write!(
                f,
                "Term {} of the {list} list is not a valid expression: {why}.",
                i + 1
            ),
            TermError::UnknownFlag(list, i, c) => write!(
                f,
                "Term {} of the {list} list has the flag '{c}'. Only 'i' is allowed.",
                i + 1
            ),
        }
    }
}

impl std::error::Error for TermError {}

#[derive(Debug, Clone)]
enum Matcher {
    /// Lower-case text.
    Plain(String),
    Pattern(Regex),
}

/// One term, ready to match.
#[derive(Debug, Clone)]
struct Term {
    text: String,
    matcher: Matcher,
}

impl Term {
    fn new(list: &'static str, index: usize, text: &str) -> Result<Term, TermError> {
        let t = text.trim();
        if t.is_empty() {
            return Err(TermError::EmptyTerm(list, index));
        }
        // `/pattern/flags`: the last slash closes the pattern.
        let split = t
            .strip_prefix('/')
            .and_then(|rest| rest.rfind('/').map(|i| rest.split_at(i)));
        let matcher = match split {
            Some((pattern, tail)) => {
                if let Some(bad) = tail[1..].chars().find(|c| *c != 'i') {
                    return Err(TermError::UnknownFlag(list, index, bad));
                }
                if pattern.is_empty() {
                    return Err(TermError::EmptyTerm(list, index));
                }
                if pattern.chars().count() > MAX_PATTERN {
                    return Err(TermError::BadPattern(
                        list,
                        index,
                        format!("more than {MAX_PATTERN} characters"),
                    ));
                }
                let re = RegexBuilder::new(pattern)
                    .case_insensitive(true)
                    .size_limit(REGEX_BYTES)
                    .build()
                    .map_err(|e| {
                        // The last line names the problem; the rest repeats the pattern.
                        let message = e.to_string();
                        let short = message.lines().last().unwrap_or("not valid").trim();
                        let short = short.trim_start_matches("error: ");
                        TermError::BadPattern(list, index, short.to_string())
                    })?;
                Matcher::Pattern(re)
            }
            None => Matcher::Plain(t.to_lowercase()),
        };
        Ok(Term {
            text: t.to_string(),
            matcher,
        })
    }

    fn found_in(&self, name: &str, lower: &str) -> bool {
        match &self.matcher {
            Matcher::Plain(p) => lower.contains(p.as_str()),
            Matcher::Pattern(re) => re.is_match(name),
        }
    }
}

/// A release profile with its terms built. An invalid one never gets here.
#[derive(Debug, Clone)]
pub struct CompiledProfile {
    name: String,
    required: Vec<Term>,
    ignored: Vec<Term>,
}

impl CompiledProfile {
    /// Validates `profile` and builds its terms.
    pub fn new(profile: &ReleaseProfile) -> Result<CompiledProfile, TermError> {
        if profile.name.trim().is_empty() {
            return Err(TermError::EmptyName);
        }
        if profile.required.len() > MAX_TERMS || profile.ignored.len() > MAX_TERMS {
            return Err(TermError::TooManyTerms);
        }
        let build = |list: &'static str, terms: &[String]| -> Result<Vec<Term>, TermError> {
            terms
                .iter()
                .enumerate()
                .map(|(i, t)| Term::new(list, i, t))
                .collect()
        };
        Ok(CompiledProfile {
            name: profile.name.trim().to_string(),
            required: build("required", &profile.required)?,
            ignored: build("ignored", &profile.ignored)?,
        })
    }
}

/// What the enabled release profiles say about one name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TermVerdict {
    /// Profiles that have required terms where none was found: the profile
    /// name and its required terms.
    pub missing: Vec<(String, Vec<String>)>,
    /// Profiles where an ignored term was found: the profile name and the
    /// terms found.
    pub ignored: Vec<(String, Vec<String>)>,
}

impl TermVerdict {
    /// Whether the name passes.
    pub fn passes(&self) -> bool {
        self.missing.is_empty() && self.ignored.is_empty()
    }
}

/// A set of release profiles.
#[derive(Debug, Clone, Default)]
pub struct TermSet {
    profiles: Vec<CompiledProfile>,
}

impl TermSet {
    /// A set from stored profiles. A profile that is off, or not valid, is
    /// skipped: a stored row must not stop every search.
    pub fn new<'a>(profiles: impl IntoIterator<Item = &'a ReleaseProfile>) -> TermSet {
        TermSet {
            profiles: profiles
                .into_iter()
                .filter(|p| p.enabled)
                .filter_map(|p| CompiledProfile::new(p).ok())
                .collect(),
        }
    }

    /// Checks `name`. Each profile with required terms needs one of them in
    /// the name; no profile may have an ignored term in the name.
    pub fn check(&self, name: &str) -> TermVerdict {
        let lower = name.to_lowercase();
        let mut verdict = TermVerdict::default();
        for p in &self.profiles {
            if !p.required.is_empty() && !p.required.iter().any(|t| t.found_in(name, &lower)) {
                verdict.missing.push((
                    p.name.clone(),
                    p.required.iter().map(|t| t.text.clone()).collect(),
                ));
            }
            let found: Vec<String> = p
                .ignored
                .iter()
                .filter(|t| t.found_in(name, &lower))
                .map(|t| t.text.clone())
                .collect();
            if !found.is_empty() {
                verdict.ignored.push((p.name.clone(), found));
            }
        }
        verdict
    }
}
