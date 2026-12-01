//! Moves a detected edge to the nearest natural boundary: the edge of a
//! silence, else a picture cut or a black frame.

use super::{Features, FPS, LOUDNESS_STEP_MS};

/// Quieter than this (dBFS) is silence.
pub const SILENCE_DB: i8 = -50;
/// Silence this long (ms) counts as a boundary.
pub const SILENCE_MIN_MS: i64 = 330;
/// Consecutive frames this many hash bits apart are a cut.
pub const CUT_BITS: u32 = 20;

/// Which edge of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// `t` (file ms) moved to a boundary within `inward` ms into the segment or
/// `outward` ms out of it. A start snaps to where a silence ends, an end to
/// where one begins; without a silence, to the nearest cut or black edge.
pub fn snap(f: &Features, t: i64, edge: Edge, inward: i64, outward: i64) -> i64 {
    let (lo, hi) = match edge {
        Edge::Start => (t - outward, t + inward),
        Edge::End => (t - inward, t + outward),
    };
    let nearest = |points: Vec<i64>| {
        points
            .into_iter()
            .filter(|p| (lo..=hi).contains(p))
            .min_by_key(|p| (p - t).abs())
    };
    let silences = silences(f);
    let quiet = silences
        .iter()
        .map(|&(s, e)| if edge == Edge::Start { e } else { s })
        .collect();
    nearest(quiet)
        .or_else(|| nearest(picture_edges(f)))
        .unwrap_or(t)
}

/// Silent spans (file ms, half-open) at least [`SILENCE_MIN_MS`] long.
pub fn silences(f: &Features) -> Vec<(i64, i64)> {
    let min = (SILENCE_MIN_MS + LOUDNESS_STEP_MS - 1) / LOUDNESS_STEP_MS;
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let at = |i: usize| f.window.start_ms + i as i64 * LOUDNESS_STEP_MS;
    for (i, l) in f.loudness.iter().enumerate() {
        match (start, *l <= SILENCE_DB) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                if (i - s) as i64 >= min {
                    out.push((at(s), at(i)));
                }
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        let i = f.loudness.len();
        if (i - s) as i64 >= min {
            out.push((at(s), at(i)));
        }
    }
    out
}

/// Times (file ms) of picture cuts and of black frames starting or ending.
pub fn picture_edges(f: &Features) -> Vec<i64> {
    let at = |i: usize| f.window.start_ms + i as i64 * 1000 / FPS;
    let mut out = Vec::new();
    for (i, w) in f.frames.windows(2).enumerate() {
        let cut = (w[0].hash ^ w[1].hash).count_ones() >= CUT_BITS;
        if cut || w[0].is_black() != w[1].is_black() {
            out.push(at(i + 1));
        }
    }
    out
}

/// Whether `from..to` (file ms) is mostly silent or black: a tail that adds
/// nothing after the credits.
pub fn is_quiet(f: &Features, from: i64, to: i64) -> bool {
    let rel = |t: i64| t - f.window.start_ms;
    let (a, b) = (rel(from).max(0), rel(to).max(0));
    let loud: Vec<i8> = f
        .loudness
        .iter()
        .copied()
        .skip((a / LOUDNESS_STEP_MS) as usize)
        .take(((b - a) / LOUDNESS_STEP_MS).max(0) as usize)
        .collect();
    let frames: Vec<bool> = f
        .frames
        .iter()
        .skip((a * FPS / 1000) as usize)
        .take(((b - a) * FPS / 1000).max(0) as usize)
        .map(|fr| fr.is_black())
        .collect();
    let silent = !loud.is_empty()
        && loud.iter().filter(|l| **l <= SILENCE_DB).count() * 10 >= loud.len() * 8;
    let black =
        !frames.is_empty() && frames.iter().filter(|b| **b).count() * 10 >= frames.len() * 8;
    loud.is_empty() && frames.is_empty() || silent || black
}
