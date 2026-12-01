//! Credits cards: runs of dark frames with a little bright text, the most
//! common credits look (white or coloured names on black).
//!
//! On its own this rule is not safe: a dark show (night scenes, dim rooms)
//! has many such runs. So it is used per season, and only where it is shown
//! to work: when the credits that audio matching found in most episodes are
//! also card runs, the same look finds the credits of the episodes whose end
//! audio matches no other episode (an episode with its own end music).
//!
//! When a season's end windows carry credits scores from a learned model
//! ([`super::score`]), a frame is a card frame when its score is high
//! enough, in place of the luma, peak and dark-share rule. Everything else
//! (runs, black gaps, learning from the season) stays the same.

use super::{Features, FPS};

/// Tuning knobs of the card rule.
#[derive(Clone, Debug)]
pub struct Params {
    /// A card frame's mean luma is at most this (0-255).
    pub luma_max: u8,
    /// Its brightest thumbnail pixel is in this range: some text, but no
    /// lit scene.
    pub peak_min: u8,
    pub peak_max: u8,
    /// Shortest run, ms.
    pub min_ms: i64,
    /// A run's median [`super::Frame::dark`] must be at least this (0-255):
    /// cards are almost all dark, a dim scene is not. 224 = 88%.
    pub dark_min: u8,
    /// A card run may start at most this long before the audio credits for
    /// its start to be noted as where the credits text starts, ms.
    pub text_lead_ms: i64,
    /// Black frames (a fade between cards) up to this long stay in a run.
    pub gap_ms: i64,
    /// Episodes with audio credits needed before cards are trusted.
    pub min_anchors: usize,
    /// Share of those whose credits are a card run.
    pub agree: f64,
    /// A run fills in credits when its length is within these factors of the
    /// season's typical card run.
    pub len_lo: f64,
    pub len_hi: f64,
    /// Use [`super::Frame::score`] instead of the luma, peak and dark rule.
    /// Set per season by the detector, when every file has scores from the
    /// same scorer.
    pub use_scores: bool,
    /// A scored frame is a card frame at this score or above.
    pub score_min: u8,
    /// Scored seasons whose cards are not trusted: a run is still taken as
    /// credits when it ends at most this long before the file ends, ms.
    pub sole_end_ms: i64,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            luma_max: 30,
            peak_min: 25,
            peak_max: 90,
            min_ms: 10_000,
            dark_min: 224,
            text_lead_ms: 30_000,
            gap_ms: 2_000,
            min_anchors: 3,
            agree: 0.75,
            len_lo: 0.6,
            len_hi: 1.6,
            use_scores: false,
            score_min: 128,
            sole_end_ms: 60_000,
        }
    }
}

/// The card runs of a window, as `(start_ms, end_ms)` file times. A run
/// ends at its last card frame; black frames inside it are kept for up to
/// [`Params::gap_ms`], any other frame ends it.
pub fn runs(f: &Features, p: &Params) -> Vec<(i64, i64)> {
    let step = 1000 / FPS;
    let time = |i: usize| f.window.start_ms + i as i64 * step;
    let mut out = Vec::new();
    // The open run: its first frame and the index after its last card frame.
    let mut open: Option<(usize, usize)> = None;
    let mut close = |run: Option<(usize, usize)>| {
        let Some((a, b)) = run else { return };
        if time(b) - time(a) < p.min_ms {
            return;
        }
        if !p.use_scores {
            let mut dark: Vec<u8> = f.frames[a..b].iter().map(|fr| fr.dark).collect();
            dark.sort_unstable();
            if dark[dark.len() / 2] < p.dark_min {
                return;
            }
        }
        out.push((time(a), time(b)));
    };
    let card = |fr: &super::Frame| {
        if p.use_scores {
            fr.score >= p.score_min
        } else {
            fr.luma <= p.luma_max && fr.peak >= p.peak_min && fr.peak <= p.peak_max
        }
    };
    for (i, fr) in f.frames.iter().enumerate() {
        if card(fr) {
            let start = open.map_or(i, |(a, _)| a);
            open = Some((start, i + 1));
        } else if !(fr.is_black() && open.is_some_and(|(_, b)| time(i + 1) - time(b) <= p.gap_ms)) {
            close(open.take());
        }
    }
    close(open);
    out
}

/// The last run that ends at most [`Params::sole_end_ms`] before the end of a
/// file `duration_ms` long: credits where nothing else in the season says
/// what they look like (scored seasons only).
pub fn last_near_end(runs: &[(i64, i64)], duration_ms: i64, p: &Params) -> Option<(i64, i64)> {
    runs.iter()
        .copied()
        .rfind(|r| duration_ms - r.1 <= p.sole_end_ms)
}

/// The run of `runs` that covers most of `span`, if it covers at least half
/// of the run.
pub fn within(runs: &[(i64, i64)], span: (i64, i64)) -> Option<(i64, i64)> {
    let overlap = |r: &(i64, i64)| (r.1.min(span.1) - r.0.max(span.0)).max(0);
    runs.iter()
        .copied()
        .filter(|r| overlap(r) * 2 >= r.1 - r.0)
        .max_by_key(overlap)
}

/// The season's typical card run length, when cards are trusted:
/// `anchors` holds, per episode with audio credits, the card run found in
/// those credits (or `None`).
pub fn season_length(anchors: &[Option<(i64, i64)>], p: &Params) -> Option<i64> {
    if anchors.len() < p.min_anchors {
        return None;
    }
    let mut lens: Vec<i64> = anchors.iter().flatten().map(|r| r.1 - r.0).collect();
    if (lens.len() as f64) < p.agree * anchors.len() as f64 {
        return None;
    }
    lens.sort_unstable();
    Some(lens[lens.len() / 2])
}

/// The credits of an episode with no audio credits: its last run whose
/// length fits the season's typical `length`.
pub fn pick(runs: &[(i64, i64)], length: i64, p: &Params) -> Option<(i64, i64)> {
    let lo = (length as f64 * p.len_lo) as i64;
    let hi = (length as f64 * p.len_hi) as i64;
    runs.iter()
        .copied()
        .rfind(|r| (lo..=hi).contains(&(r.1 - r.0)))
}
