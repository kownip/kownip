//! Picks the segments a file shows from its candidates (design 5.1).
//!
//! Per kind, the first tier that has a candidate wins: manual, chapter, two
//! sources that agree, detection, one community source that passed the file
//! check. A candidate that failed the check is never shown. Plex candidates
//! are tuning input and never resolved. A locked kind keeps its segments (none
//! at all, if the admin cleared it) and is not resolved again.

use super::check::check;
use super::{Candidate, Kind, Segment, Source, AGREE_MS};

/// Confidence added when two sources agree.
const AGREEMENT_BOOST: f64 = 0.1;

/// Resolves `candidates` for a file of `duration_ms`. `locked_kinds` are the
/// kinds an admin locked and `locked` their segments: those are returned
/// unchanged, and a locked kind with no segment stays empty.
pub fn resolve(
    candidates: &[Candidate],
    duration_ms: i64,
    locked_kinds: &[Kind],
    locked: &[Segment],
) -> Vec<Segment> {
    let usable: Vec<Candidate> = candidates
        .iter()
        .filter(|c| c.source != Source::Plex)
        .filter_map(|c| {
            if c.source == Source::Manual {
                Some(c.clone())
            } else {
                check(c, duration_ms, candidates).ok()
            }
        })
        .collect();

    let mut out: Vec<Segment> = locked.to_vec();
    for kind in Kind::ALL {
        if locked_kinds.contains(&kind) || locked.iter().any(|s| s.kind == kind) {
            continue;
        }
        let of_kind: Vec<&Candidate> = usable.iter().filter(|c| c.kind == kind).collect();
        let mut chosen = pick(&of_kind);
        if kind == Kind::Credits {
            mark_final(&mut chosen);
        }
        out.extend(chosen);
    }
    out.sort_by_key(|s| (s.start_ms, s.kind));
    out
}

/// The segments of one kind, by tier.
fn pick(cands: &[&Candidate]) -> Vec<Segment> {
    for source in [Source::Manual, Source::Chapter] {
        let tier: Vec<Segment> = cands
            .iter()
            .filter(|c| c.source == source)
            .map(|c| segment(c, c.confidence))
            .collect();
        if !tier.is_empty() {
            return tier;
        }
    }

    let rest: Vec<&Candidate> = cands
        .iter()
        .copied()
        .filter(|c| c.source.is_detection() || c.source.is_community())
        .collect();
    let agreed = agreements(&rest);
    if !agreed.is_empty() {
        return agreed;
    }

    if let Some(source) = best_source(&rest, Source::is_detection) {
        return of_source(&rest, source);
    }
    if let Some(source) = best_source(&rest, Source::is_community) {
        return of_source(&rest, source);
    }
    Vec::new()
}

/// One segment per pair of candidates from different sources whose edges are
/// within [`AGREE_MS`]. The pair's detection candidate is kept (else the more
/// confident one). Overlapping results keep the first by start.
fn agreements(cands: &[&Candidate]) -> Vec<Segment> {
    let mut found: Vec<Segment> = Vec::new();
    for (i, a) in cands.iter().enumerate() {
        for b in &cands[i + 1..] {
            if a.source == b.source || !edges_agree(a, b) {
                continue;
            }
            let keep = if a.source.is_detection() != b.source.is_detection() {
                if a.source.is_detection() {
                    a
                } else {
                    b
                }
            } else if b.confidence > a.confidence {
                b
            } else {
                a
            };
            let confidence = (a.confidence.max(b.confidence) + AGREEMENT_BOOST).min(1.0);
            found.push(segment(keep, confidence));
        }
    }
    found.sort_by_key(|s| s.start_ms);
    let mut out: Vec<Segment> = Vec::new();
    for s in found {
        let overlaps = out.iter().any(|o| overlap(o, &s));
        if !overlaps {
            out.push(s);
        }
    }
    out
}

/// Whether both edges are within [`AGREE_MS`]. An open end only agrees with
/// another open end or one within the tolerance of it, so both are compared
/// as given (`None` against a number never agrees).
pub(super) fn edges_agree(a: &Candidate, b: &Candidate) -> bool {
    if (a.start_ms - b.start_ms).abs() > AGREE_MS {
        return false;
    }
    match (a.end_ms, b.end_ms) {
        (Some(x), Some(y)) => (x - y).abs() <= AGREE_MS,
        (None, None) => true,
        _ => false,
    }
}

fn overlap(a: &Segment, b: &Segment) -> bool {
    let a_end = a.end_ms.unwrap_or(i64::MAX);
    let b_end = b.end_ms.unwrap_or(i64::MAX);
    a.start_ms < b_end && b.start_ms < a_end
}

/// The source, among those `filter` accepts, with the most confident
/// candidate. Ties go to the source listed first in [`Source::ALL`].
fn best_source(cands: &[&Candidate], filter: fn(Source) -> bool) -> Option<Source> {
    let mut best: Option<(Source, f64)> = None;
    for source in Source::ALL.into_iter().filter(|s| filter(*s)) {
        let top = cands
            .iter()
            .filter(|c| c.source == source)
            .map(|c| c.confidence)
            .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v))));
        if let Some(top) = top {
            if best.is_none_or(|(_, b)| top > b) {
                best = Some((source, top));
            }
        }
    }
    best.map(|(s, _)| s)
}

fn of_source(cands: &[&Candidate], source: Source) -> Vec<Segment> {
    cands
        .iter()
        .filter(|c| c.source == source)
        .map(|c| segment(c, c.confidence))
        .collect()
}

fn segment(c: &Candidate, confidence: f64) -> Segment {
    Segment {
        kind: c.kind,
        start_ms: c.start_ms,
        end_ms: c.end_ms,
        is_final: c.is_final,
        source: c.source,
        confidence,
        locked: false,
    }
}

/// Exactly one credits block is final: the last one marked final by its
/// source, else the last by start.
fn mark_final(credits: &mut [Segment]) {
    if credits.is_empty() {
        return;
    }
    credits.sort_by_key(|s| s.start_ms);
    let last_marked = credits.iter().rposition(|s| s.is_final);
    let idx = last_marked.unwrap_or(credits.len() - 1);
    for (i, s) in credits.iter_mut().enumerate() {
        s.is_final = i == idx;
    }
}
