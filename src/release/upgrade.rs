//! Whether a release should replace the file a title has.

use serde::{Deserialize, Serialize};

use super::profile::Profile;
use super::quality::Quality;
use super::reason::Reason;
use super::Revision;

/// What the profile says about propers and repacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Propers {
    /// A proper or repack replaces a file of the same quality.
    #[default]
    PreferAndUpgrade,
    /// A proper or repack never replaces a file by itself.
    DoNotUpgrade,
    /// A proper or repack is not better by itself; only the format score counts.
    DoNotPrefer,
}

/// A file or a release, as the upgrade rules see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Held {
    /// The quality.
    pub quality: Quality,
    /// The revision.
    pub revision: Revision,
    /// The format score under the profile.
    pub format_score: i32,
}

fn revision_key(r: Revision) -> (u8, u8) {
    (r.real, r.version)
}

/// Decides if `new` should replace `file` under `profile`. The checks run in
/// order; the first one that applies gives the reason. [`Reason::accepts`]
/// tells if the release is taken.
pub fn is_upgrade(profile: &Profile, file: &Held, new: &Held, propers: Propers) -> Reason {
    let file_rank = profile.rank(file.quality);
    let new_rank = profile.rank(new.quality);
    let better = new_rank > file_rank;
    let same = new.quality == file.quality;
    let cutoff_met = profile.quality_cutoff_met(file.quality);

    if better && !cutoff_met {
        return Reason::BetterQuality;
    }
    if new_rank < file_rank {
        return Reason::WorseQuality;
    }
    let rev_new = revision_key(new.revision);
    let rev_file = revision_key(file.revision);
    if same && rev_new > rev_file && propers == Propers::PreferAndUpgrade {
        return Reason::BetterRevision;
    }
    if !profile.upgrade_allowed {
        return Reason::UpgradesDisabled;
    }
    if same && rev_new < rev_file && propers != Propers::DoNotPrefer {
        return Reason::WorseRevision;
    }
    if better && cutoff_met {
        return Reason::CutoffMet;
    }
    if new.format_score <= file.format_score {
        return Reason::FormatScoreNotHigher;
    }
    if profile.formats.cutoff > 0 && file.format_score >= profile.formats.cutoff {
        return Reason::FormatCutoffMet;
    }
    if new.format_score - file.format_score < profile.formats.min_upgrade {
        return Reason::FormatGainTooSmall;
    }
    Reason::BetterFormatScore
}
