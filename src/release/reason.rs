//! Reason codes: why a release is taken or refused. A code is stable (clients
//! may branch on it); the text is for people.

use serde::Serialize;

/// The reason behind an upgrade decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The new quality ranks higher and the file has not reached the cutoff.
    BetterQuality,
    /// Same quality; the new release is a proper, repack or `REAL`.
    BetterRevision,
    /// Same quality and revision; the new release has a higher format score.
    BetterFormatScore,
    /// The new quality ranks lower.
    WorseQuality,
    /// The profile does not allow upgrades.
    UpgradesDisabled,
    /// Same quality; the file has the better revision.
    WorseRevision,
    /// The new quality ranks higher, but the file has reached the cutoff.
    CutoffMet,
    /// The format score is not higher than the file's.
    FormatScoreNotHigher,
    /// The file has reached the format score cutoff.
    FormatCutoffMet,
    /// The format score gain is below the minimum upgrade.
    FormatGainTooSmall,
}

impl Reason {
    /// Every reason, accepts first.
    pub const ALL: [Reason; 10] = [
        Reason::BetterQuality,
        Reason::BetterRevision,
        Reason::BetterFormatScore,
        Reason::WorseQuality,
        Reason::UpgradesDisabled,
        Reason::WorseRevision,
        Reason::CutoffMet,
        Reason::FormatScoreNotHigher,
        Reason::FormatCutoffMet,
        Reason::FormatGainTooSmall,
    ];

    /// The stable code, as it goes on the wire.
    pub fn code(self) -> &'static str {
        match self {
            Reason::BetterQuality => "better_quality",
            Reason::BetterRevision => "better_revision",
            Reason::BetterFormatScore => "better_format_score",
            Reason::WorseQuality => "worse_quality",
            Reason::UpgradesDisabled => "upgrades_disabled",
            Reason::WorseRevision => "worse_revision",
            Reason::CutoffMet => "cutoff_met",
            Reason::FormatScoreNotHigher => "format_score_not_higher",
            Reason::FormatCutoffMet => "format_cutoff_met",
            Reason::FormatGainTooSmall => "format_gain_too_small",
        }
    }

    /// A short text for people.
    pub fn text(self) -> &'static str {
        match self {
            Reason::BetterQuality => "The quality is better than the file's.",
            Reason::BetterRevision => "The release is a newer revision of the same quality.",
            Reason::BetterFormatScore => "The format score is higher than the file's.",
            Reason::WorseQuality => "The quality is worse than the file's.",
            Reason::UpgradesDisabled => "The profile does not allow upgrades.",
            Reason::WorseRevision => "The file is a newer revision.",
            Reason::CutoffMet => "The file already has the cutoff quality.",
            Reason::FormatScoreNotHigher => "The format score is not higher than the file's.",
            Reason::FormatCutoffMet => "The file already has the cutoff format score.",
            Reason::FormatGainTooSmall => "The format score gain is below the minimum upgrade.",
        }
    }

    /// Whether this reason takes the release.
    pub fn accepts(self) -> bool {
        matches!(
            self,
            Reason::BetterQuality | Reason::BetterRevision | Reason::BetterFormatScore
        )
    }
}
