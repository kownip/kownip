//! A quality profile: which qualities are wanted, in which order, and when a
//! file is good enough.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::format::{total_score, FormatScore, MAX_SCORE};
use super::quality::Quality;
use super::size::{LimitsError, SizeLimits};

/// One step of a profile. A step holds one quality, or a named group of
/// qualities that rank the same (a group of `WEBDL-1080p` and `WEBRip-1080p`
/// is one step; the format score then breaks the tie).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// The group name. `None` for a step with one quality.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The qualities of the step. Never empty.
    pub qualities: Vec<Quality>,
    /// Whether a release in this step may be taken.
    pub allowed: bool,
}

/// The size limits a profile sets for one quality, in MB per minute of
/// runtime. They replace the global limits of that quality for this profile.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QualitySize {
    /// The quality. It must be in one of the profile's items.
    pub quality: Quality,
    /// The limits.
    #[serde(flatten)]
    pub limits: SizeLimits,
}

/// Format score settings: three limits on the sum of the scores of the
/// custom formats a release matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatScores {
    /// A release below this score is refused.
    pub min: i32,
    /// A file at or above this score is never upgraded. 0 means no cutoff.
    pub cutoff: i32,
    /// An upgrade must raise the score by at least this much.
    pub min_upgrade: i32,
}

impl Default for FormatScores {
    fn default() -> Self {
        FormatScores {
            min: 0,
            cutoff: 0,
            min_upgrade: 1,
        }
    }
}

/// A quality profile. Items go from worst to best: a later item ranks higher.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// The name people see. Unique among profiles.
    pub name: String,
    /// The steps, worst first.
    pub items: Vec<Item>,
    /// The index of the item that is good enough. A file at or above it is not
    /// replaced by a better quality.
    pub cutoff: usize,
    /// Whether a file may be replaced by a better release.
    pub upgrade_allowed: bool,
    /// The format score settings.
    #[serde(default)]
    pub formats: FormatScores,
    /// The score each custom format adds when a release matches it. A format
    /// with no entry adds nothing.
    #[serde(default)]
    pub scores: Vec<FormatScore>,
    /// Size limits for single qualities. A quality with no entry uses the
    /// global limits.
    #[serde(default)]
    pub sizes: Vec<QualitySize>,
}

/// Why a profile is not valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    /// The name is empty.
    EmptyName,
    /// There are no items.
    NoItems,
    /// An item has no qualities.
    EmptyItem(usize),
    /// An item with more than one quality has no name.
    UnnamedGroup(usize),
    /// A name is empty, or used by two items.
    BadGroupName(usize),
    /// A quality is in two items, or twice in one.
    DuplicateQuality(Quality),
    /// No item is allowed.
    NothingAllowed,
    /// The cutoff index is past the last item.
    CutoffOutOfRange,
    /// The cutoff item is not allowed.
    CutoffNotAllowed,
    /// The minimum upgrade score is below 1.
    MinUpgradeBelowOne,
    /// The score cutoff is set and below the minimum score.
    ScoreCutoffBelowMin,
    /// A format has two scores.
    DuplicateScore(String),
    /// A score, or a score setting, is beyond the limit.
    ScoreTooLarge,
    /// A size limit is for a quality that no item of the profile holds.
    SizeNotInProfile(Quality),
    /// A quality has two size limits.
    DuplicateSize(Quality),
    /// The limits of a quality are not usable.
    InvalidSize(Quality, LimitsError),
}

impl ProfileError {
    /// The quality a size error is about.
    pub fn quality(&self) -> Option<Quality> {
        match self {
            ProfileError::SizeNotInProfile(q)
            | ProfileError::DuplicateSize(q)
            | ProfileError::InvalidSize(q, _) => Some(*q),
            _ => None,
        }
    }

    /// A stable code, for the API.
    pub fn code(&self) -> &'static str {
        match self {
            ProfileError::EmptyName => "empty_name",
            ProfileError::NoItems => "no_items",
            ProfileError::EmptyItem(_) => "empty_item",
            ProfileError::UnnamedGroup(_) => "unnamed_group",
            ProfileError::BadGroupName(_) => "bad_group_name",
            ProfileError::DuplicateQuality(_) => "duplicate_quality",
            ProfileError::NothingAllowed => "nothing_allowed",
            ProfileError::CutoffOutOfRange => "cutoff_out_of_range",
            ProfileError::CutoffNotAllowed => "cutoff_not_allowed",
            ProfileError::MinUpgradeBelowOne => "min_upgrade_below_one",
            ProfileError::ScoreCutoffBelowMin => "score_cutoff_below_min",
            ProfileError::DuplicateScore(_) => "duplicate_score",
            ProfileError::ScoreTooLarge => "score_too_large",
            ProfileError::SizeNotInProfile(_) => "size_not_in_profile",
            ProfileError::DuplicateSize(_) => "duplicate_size",
            ProfileError::InvalidSize(..) => "invalid_size",
        }
    }
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProfileError::EmptyName => f.write_str("The profile needs a name."),
            ProfileError::NoItems => f.write_str("The profile needs at least one quality."),
            ProfileError::EmptyItem(i) => write!(f, "Item {} has no quality.", i + 1),
            ProfileError::UnnamedGroup(i) => {
                write!(f, "Item {} is a group and needs a name.", i + 1)
            }
            ProfileError::BadGroupName(i) => {
                write!(f, "Item {} needs a name that no other item uses.", i + 1)
            }
            ProfileError::DuplicateQuality(q) => write!(f, "{q} is in the profile more than once."),
            ProfileError::NothingAllowed => f.write_str("At least one quality must be allowed."),
            ProfileError::CutoffOutOfRange => f.write_str("The cutoff is not one of the items."),
            ProfileError::CutoffNotAllowed => f.write_str("The cutoff must be an allowed item."),
            ProfileError::MinUpgradeBelowOne => {
                f.write_str("The minimum upgrade score must be 1 or more.")
            }
            ProfileError::ScoreCutoffBelowMin => {
                f.write_str("The cutoff score must not be below the minimum score.")
            }
            ProfileError::DuplicateScore(_) => {
                f.write_str("A custom format has more than one score.")
            }
            ProfileError::ScoreTooLarge => write!(
                f,
                "A score or score setting must be between -{MAX_SCORE} and {MAX_SCORE}."
            ),
            ProfileError::SizeNotInProfile(q) => {
                write!(f, "{q} has size limits but is not in the profile.")
            }
            ProfileError::DuplicateSize(q) => {
                write!(f, "{q} has more than one set of size limits.")
            }
            ProfileError::InvalidSize(q, e) => write!(f, "{q}: {}", e.text()),
        }
    }
}

impl std::error::Error for ProfileError {}

impl Profile {
    /// Checks the profile. Stored and received profiles go through this.
    pub fn validate(&self) -> Result<(), ProfileError> {
        if self.name.trim().is_empty() {
            return Err(ProfileError::EmptyName);
        }
        if self.items.is_empty() {
            return Err(ProfileError::NoItems);
        }
        let mut qualities = HashSet::new();
        let mut names = HashSet::new();
        for (i, item) in self.items.iter().enumerate() {
            if item.qualities.is_empty() {
                return Err(ProfileError::EmptyItem(i));
            }
            match &item.name {
                None if item.qualities.len() > 1 => return Err(ProfileError::UnnamedGroup(i)),
                Some(n) if n.trim().is_empty() || !names.insert(n.trim().to_lowercase()) => {
                    return Err(ProfileError::BadGroupName(i))
                }
                _ => {}
            }
            for q in &item.qualities {
                if !qualities.insert(*q) {
                    return Err(ProfileError::DuplicateQuality(*q));
                }
            }
        }
        if !self.items.iter().any(|i| i.allowed) {
            return Err(ProfileError::NothingAllowed);
        }
        match self.items.get(self.cutoff) {
            None => return Err(ProfileError::CutoffOutOfRange),
            Some(item) if !item.allowed => return Err(ProfileError::CutoffNotAllowed),
            Some(_) => {}
        }
        let too_large = |v: i32| v.unsigned_abs() > MAX_SCORE as u32;
        if too_large(self.formats.min)
            || too_large(self.formats.cutoff)
            || too_large(self.formats.min_upgrade)
            || self.scores.iter().any(|s| too_large(s.score))
        {
            return Err(ProfileError::ScoreTooLarge);
        }
        let mut scored = HashSet::new();
        for s in &self.scores {
            if !scored.insert(s.format.as_str()) {
                return Err(ProfileError::DuplicateScore(s.format.clone()));
            }
        }
        let mut sized = HashSet::new();
        for s in &self.sizes {
            if !qualities.contains(&s.quality) {
                return Err(ProfileError::SizeNotInProfile(s.quality));
            }
            if !sized.insert(s.quality) {
                return Err(ProfileError::DuplicateSize(s.quality));
            }
            s.limits
                .validate()
                .map_err(|e| ProfileError::InvalidSize(s.quality, e))?;
        }
        if self.formats.min_upgrade < 1 {
            return Err(ProfileError::MinUpgradeBelowOne);
        }
        if self.formats.cutoff > 0 && self.formats.cutoff < self.formats.min {
            return Err(ProfileError::ScoreCutoffBelowMin);
        }
        Ok(())
    }

    /// The rank of `quality`: the index of its item. `None` when the profile
    /// does not hold it; that ranks below every item. Qualities in one item
    /// have the same rank.
    pub fn rank(&self, quality: Quality) -> Option<usize> {
        self.items
            .iter()
            .position(|i| i.qualities.contains(&quality))
    }

    /// Whether `quality` is in an allowed item.
    pub fn allows(&self, quality: Quality) -> bool {
        self.rank(quality).is_some_and(|r| self.items[r].allowed)
    }

    /// Whether the quality alone has reached the cutoff.
    pub fn quality_cutoff_met(&self, quality: Quality) -> bool {
        self.rank(quality).is_some_and(|r| r >= self.cutoff)
    }

    /// Whether a file of `quality` and `format_score` is good enough: the
    /// quality has reached the cutoff and, if the profile has a score cutoff,
    /// the score has reached it too.
    pub fn cutoff_met(&self, quality: Quality, format_score: i32) -> bool {
        self.quality_cutoff_met(quality)
            && (self.formats.cutoff <= 0 || format_score >= self.formats.cutoff)
    }

    /// The score of a release that matches the custom formats `matched` (ids).
    pub fn format_score(&self, matched: &[&str]) -> i32 {
        total_score(&self.scores, matched)
    }

    /// Whether a release with `format_score` reaches the minimum score.
    pub fn score_allows(&self, format_score: i32) -> bool {
        format_score >= self.formats.min
    }
}
