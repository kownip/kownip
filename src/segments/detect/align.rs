//! Aligns two Chromaprint sequences: finds the longest run where they carry
//! the same audio at some offset.
//!
//! Exact item matches vote for offsets (an inverted index of the second
//! sequence); for the most voted offsets the items are compared by Hamming
//! distance, and the longest run of close items, allowing short gaps, wins.

use std::collections::HashMap;

/// Alignment knobs, in Chromaprint items (about 124 ms each).
#[derive(Clone, Debug)]
pub struct Params {
    /// Items at most this many bits apart match.
    pub max_bits: u32,
    /// A run may skip this many non-matching items.
    pub max_gap: usize,
    /// Runs shorter than this are dropped.
    pub min_len: usize,
    /// How many of the most voted offsets are tried.
    pub max_shifts: usize,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            max_bits: 6,
            max_gap: 28,
            min_len: 64,
            max_shifts: 24,
        }
    }
}

/// A run found in both sequences: half-open item ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub a: (usize, usize),
    pub b: (usize, usize),
    /// Matching items inside the run.
    pub score: usize,
}

/// The longest shared run of `a` and `b`, if any is at least `min_len` long.
pub fn align(a: &[u32], b: &[u32], p: &Params) -> Option<Match> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let mut index: HashMap<u32, Vec<u32>> = HashMap::new();
    for (j, v) in b.iter().enumerate() {
        index.entry(*v).or_default().push(j as u32);
    }
    let mut votes: HashMap<i64, usize> = HashMap::new();
    for (i, v) in a.iter().enumerate() {
        if let Some(js) = index.get(v) {
            for &j in js {
                *votes.entry(i64::from(j) - i as i64).or_default() += 1;
            }
        }
    }
    let mut shifts: Vec<(i64, usize)> = votes.into_iter().collect();
    shifts.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
    shifts.truncate(p.max_shifts);

    let mut best: Option<Match> = None;
    for (shift, _) in shifts {
        let Some(m) = run_at(a, b, shift, p) else {
            continue;
        };
        let better = match &best {
            None => true,
            Some(cur) => (m.a.1 - m.a.0, m.score) > (cur.a.1 - cur.a.0, cur.score),
        };
        if better {
            best = Some(m);
        }
    }
    best
}

/// The longest run of `a[i]` close to `b[i + shift]`.
fn run_at(a: &[u32], b: &[u32], shift: i64, p: &Params) -> Option<Match> {
    let lo = (-shift).max(0) as usize;
    let hi = (a.len() as i64).min(b.len() as i64 - shift);
    if hi <= lo as i64 {
        return None;
    }
    let hi = hi as usize;
    let mut best: Option<(usize, usize, usize)> = None;
    let mut run: Option<(usize, usize, usize)> = None; // first, last, matches
    let close = |run: (usize, usize, usize), best: &mut Option<(usize, usize, usize)>| {
        let len = run.1 - run.0 + 1;
        if len >= p.min_len && best.is_none_or(|b| len > b.1 - b.0 + 1) {
            *best = Some(run);
        }
    };
    for (i, ai) in a.iter().enumerate().take(hi).skip(lo) {
        let j = (i as i64 + shift) as usize;
        if (ai ^ b[j]).count_ones() > p.max_bits {
            continue;
        }
        run = match run {
            Some((first, last, n)) if i - last <= p.max_gap + 1 => Some((first, i, n + 1)),
            Some(r) => {
                close(r, &mut best);
                Some((i, i, 1))
            }
            None => Some((i, i, 1)),
        };
    }
    if let Some(r) = run {
        close(r, &mut best);
    }
    let (first, last, score) = best?;
    let s = shift;
    Some(Match {
        a: (first, last + 1),
        b: ((first as i64 + s) as usize, (last as i64 + s) as usize + 1),
        score,
    })
}
