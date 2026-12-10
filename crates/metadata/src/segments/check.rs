//! The file check (design 5.2): cheap tests, with no media reads, that a
//! candidate timed on some release fits this file.

use super::{Candidate, Kind, AGREE_MS};

/// How far an end may run past the file before the candidate is rejected
/// (container durations differ by a frame or two between tools).
const END_SLACK_MS: i64 = 1_000;

/// A reference duration this close to the file's is the same cut.
const SAME_CUT_MS: i64 = 2_000;

/// PAL speed-up: a 23.976 fps film played at 25 fps.
const PAL_RATIO: f64 = 25.0 / 23.976;

/// How close a duration ratio must be to [`PAL_RATIO`] (or its inverse).
const PAL_TOLERANCE: f64 = 0.003;

/// Community credits that end more than this before the file end are from
/// another cut, unless a post-credits scene covers the gap.
const CREDITS_GAP_MS: i64 = 30_000;

/// Why a candidate failed the check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    /// Starts before 0, at or after the end of the file, or ends past it.
    OutOfRange,
    /// Ends at or before it starts.
    Empty,
    /// Its reference duration is neither this file's nor a PAL speed-up of it.
    DifferentCut,
    /// Community credits that end well before the file end with no
    /// post-credits scene after them.
    CreditsGap,
}

/// Checks `candidate` against a file of `duration_ms`. `others` are every
/// candidate of the file (the post-credits rule reads them). On success it
/// returns the candidate as it applies to this file: scaled for a PAL
/// speed-up and with its end clamped to the file.
pub fn check(
    candidate: &Candidate,
    duration_ms: i64,
    others: &[Candidate],
) -> Result<Candidate, Reject> {
    let mut c = candidate.clone();
    if let Some(reference) = c.ref_duration_ms.filter(|r| *r > 0) {
        if (reference - duration_ms).abs() > SAME_CUT_MS {
            let ratio = duration_ms as f64 / reference as f64;
            let pal = (ratio - PAL_RATIO).abs() < PAL_TOLERANCE
                || (ratio - 1.0 / PAL_RATIO).abs() < PAL_TOLERANCE;
            if !pal {
                return Err(Reject::DifferentCut);
            }
            c.start_ms = (c.start_ms as f64 * ratio).round() as i64;
            c.end_ms = c.end_ms.map(|e| (e as f64 * ratio).round() as i64);
            c.ref_duration_ms = Some(duration_ms);
        }
    }

    if c.start_ms < 0 || c.start_ms >= duration_ms {
        return Err(Reject::OutOfRange);
    }
    if let Some(end) = c.end_ms {
        if end > duration_ms + END_SLACK_MS {
            return Err(Reject::OutOfRange);
        }
        if end <= c.start_ms {
            return Err(Reject::Empty);
        }
        if end > duration_ms {
            c.end_ms = Some(duration_ms);
        }
    }

    if c.kind == Kind::Credits && c.source.is_community() && is_last_credits(&c, others) {
        let end = c.end_or(duration_ms);
        if duration_ms - end > CREDITS_GAP_MS && !post_credits_covers(end, duration_ms, others) {
            return Err(Reject::CreditsGap);
        }
    }
    Ok(c)
}

/// Whether no other credits candidate of the same source starts after `c`.
fn is_last_credits(c: &Candidate, others: &[Candidate]) -> bool {
    !others
        .iter()
        .any(|o| o.source == c.source && o.kind == Kind::Credits && o.start_ms > c.start_ms)
}

/// Whether a post-credits candidate (any source) starts near `credits_end`
/// and runs to within the gap allowance of the file end.
fn post_credits_covers(credits_end: i64, duration_ms: i64, others: &[Candidate]) -> bool {
    others.iter().any(|o| {
        o.kind == Kind::PostCredits
            && (o.start_ms - credits_end).abs() <= AGREE_MS
            && duration_ms - o.end_or(duration_ms) <= CREDITS_GAP_MS
    })
}

/// Whether community candidates that pass the check cover every kind in
/// `kinds` (the "skip detection where community times fit" setting). Pass
/// only the candidates of the file's current content key.
pub fn community_covers(candidates: &[Candidate], duration_ms: i64, kinds: &[Kind]) -> bool {
    kinds.iter().all(|kind| {
        candidates.iter().any(|c| {
            c.source.is_community() && c.kind == *kind && check(c, duration_ms, candidates).is_ok()
        })
    })
}
