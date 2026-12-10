//! The evaluation harness (design 6): builds a gold set from a Plex database
//! and the IntroDB export, and scores any source against it.
//!
//! Everything is keyed by episode (series IMDb id, season, episode), not by
//! file: the Plex server that supplies the markers need not share files with
//! moss. The universe is every Plex episode whose series has an IMDb id.
//!
//! - Coverage: episodes with an intro (credits) in Plex, in IntroDB, in either.
//! - Agreement: every distinct Plex marker (intro, and the final credits block)
//!   paired with IntroDB's row of the same episode and kind (`outro` for
//!   credits; the export's last row when it has several).
//! - Gold: a pair whose starts, and ends when both are known, are within
//!   [`AGREE_MS`]. The gold edge is the midpoint of the two.
//! - Disagreements: pairs whose starts differ by more than [`AGREE_MS`],
//!   listed for review by hand with each scored source's value.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use super::introdb::{EpisodeKey, Index};
use super::plex::{Item, ItemKind};
use super::{Candidate, Kind, Source, AGREE_MS};

/// One scored source's candidates by episode and kind.
type ByEpisode<'a> = HashMap<(&'a EpisodeKey, Kind), Vec<&'a Candidate>>;

/// The kinds both Plex and IntroDB give.
pub const KINDS: [Kind; 2] = [Kind::Intro, Kind::Credits];

/// Episodes with a segment of one kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    pub plex: usize,
    pub introdb: usize,
    pub either: usize,
}

/// One Plex marker paired with IntroDB's row.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub key: EpisodeKey,
    pub kind: Kind,
    pub plex: (i64, Option<i64>),
    pub introdb: (i64, Option<i64>),
}

impl Pair {
    /// Start difference in ms.
    pub fn start_diff(&self) -> i64 {
        (self.plex.0 - self.introdb.0).abs()
    }

    /// End difference in ms, when both ends are known.
    pub fn end_diff(&self) -> Option<i64> {
        match (self.plex.1, self.introdb.1) {
            (Some(a), Some(b)) => Some((a - b).abs()),
            _ => None,
        }
    }

    /// Whether the pair is gold: starts, and ends when both are known, agree.
    pub fn is_gold(&self) -> bool {
        self.start_diff() <= AGREE_MS && self.end_diff().is_none_or(|d| d <= AGREE_MS)
    }
}

/// Edge statistics over a list of differences (ms).
#[derive(Clone, Debug, PartialEq)]
pub struct Diffs {
    pub n: usize,
    /// Seconds; the mean of the middle two for an even count.
    pub median_s: f64,
    pub within_2s: f64,
    pub within_5s: f64,
    pub over_30s: f64,
}

impl Diffs {
    /// Statistics of `diffs_ms`; `None` when empty.
    pub fn of(diffs_ms: &[i64]) -> Option<Diffs> {
        if diffs_ms.is_empty() {
            return None;
        }
        let mut d: Vec<i64> = diffs_ms.to_vec();
        d.sort_unstable();
        let n = d.len();
        let median_ms = if n % 2 == 1 {
            d[n / 2] as f64
        } else {
            (d[n / 2 - 1] + d[n / 2]) as f64 / 2.0
        };
        let share = |f: &dyn Fn(i64) -> bool| d.iter().filter(|x| f(**x)).count() as f64 / n as f64;
        Some(Diffs {
            n,
            median_s: median_ms / 1000.0,
            within_2s: share(&|x| x <= 2_000),
            within_5s: share(&|x| x <= 5_000),
            over_30s: share(&|x| x > 30_000),
        })
    }
}

/// The gold set and what it was built from.
#[derive(Debug, Default)]
pub struct Harness {
    /// Plex episodes whose series has an IMDb id.
    pub episodes: usize,
    pub coverage: HashMap<Kind, Coverage>,
    pub pairs: Vec<Pair>,
    /// Gold edges per episode and kind.
    pub gold: HashMap<(EpisodeKey, Kind), (i64, Option<i64>)>,
    /// Episode keys (with their kind) where Plex or IntroDB has a segment.
    known: HashSet<(EpisodeKey, Kind)>,
    /// Every episode key in the universe.
    universe: HashSet<EpisodeKey>,
    /// Durations (ms) of the Plex files of each episode.
    plex_durations: HashMap<EpisodeKey, Vec<i64>>,
}

/// A file whose duration is this close to a Plex file's is the release Plex
/// marked.
pub const SAME_RELEASE_MS: i64 = 2_000;

impl Harness {
    /// Builds the harness from Plex items and the IntroDB export.
    pub fn new(items: &[Item], introdb: &Index) -> Harness {
        let mut h = Harness::default();
        let mut tuples: HashSet<(EpisodeKey, Kind, i64, Option<i64>, bool)> = HashSet::new();
        let mut ordered: Vec<(EpisodeKey, Kind, i64, Option<i64>)> = Vec::new();

        for item in items
            .iter()
            .filter(|i| i.kind == ItemKind::Episode && !i.imdb_ids.is_empty())
        {
            h.episodes += 1;
            let keys: Vec<EpisodeKey> = match (item.season, item.episode) {
                (Some(s), Some(e)) => item.imdb_ids.iter().map(|i| (i.clone(), s, e)).collect(),
                _ => Vec::new(),
            };
            h.universe.extend(keys.iter().cloned());
            for k in &keys {
                h.plex_durations
                    .entry(k.clone())
                    .or_default()
                    .extend(item.parts.iter().filter_map(|p| p.duration_ms));
            }
            for kind in KINDS {
                let in_plex = item.markers.iter().any(|m| m.kind == kind);
                let in_introdb = keys.iter().any(|k| {
                    introdb
                        .episode(&k.0, k.1, k.2)
                        .iter()
                        .any(|r| r.kind == kind)
                });
                let c = h.coverage.entry(kind).or_default();
                c.plex += usize::from(in_plex);
                c.introdb += usize::from(in_introdb);
                c.either += usize::from(in_plex || in_introdb);
                if in_plex || in_introdb {
                    for k in &keys {
                        h.known.insert((k.clone(), kind));
                    }
                }
            }
            for key in &keys {
                for m in &item.markers {
                    if m.kind == Kind::Credits && !m.is_final {
                        continue;
                    }
                    if tuples.insert((key.clone(), m.kind, m.start_ms, m.end_ms, m.is_final)) {
                        ordered.push((key.clone(), m.kind, m.start_ms, m.end_ms));
                    }
                }
            }
        }

        for (key, kind, start, end) in ordered {
            let Some(row) = introdb
                .episode(&key.0, key.1, key.2)
                .iter()
                .rev()
                .find(|r| r.kind == kind)
            else {
                continue;
            };
            let pair = Pair {
                key,
                kind,
                plex: (start, end),
                introdb: (row.start_ms, row.end_ms),
            };
            if pair.is_gold() {
                let mid = |a: i64, b: i64| (a + b) / 2;
                let end = match (pair.plex.1, pair.introdb.1) {
                    (Some(a), Some(b)) => Some(mid(a, b)),
                    (a, b) => a.or(b),
                };
                h.gold
                    .entry((pair.key.clone(), kind))
                    .or_insert((mid(pair.plex.0, pair.introdb.0), end));
            }
            h.pairs.push(pair);
        }
        h
    }

    /// Start and end statistics of the Plex/IntroDB pairs of `kind`.
    pub fn agreement(&self, kind: Kind) -> (Option<Diffs>, Option<Diffs>) {
        let of_kind: Vec<&Pair> = self.pairs.iter().filter(|p| p.kind == kind).collect();
        let starts: Vec<i64> = of_kind.iter().map(|p| p.start_diff()).collect();
        let ends: Vec<i64> = of_kind.iter().filter_map(|p| p.end_diff()).collect();
        (Diffs::of(&starts), Diffs::of(&ends))
    }

    /// Scores `candidates` (one source) against the gold set.
    pub fn score(&self, candidates: &[(EpisodeKey, Candidate)]) -> HashMap<Kind, Score> {
        self.score_files(candidates, &HashMap::new())
    }

    /// [`Harness::score`], skipping gold for episodes whose scanned file (its
    /// duration in `durations`) is not the release Plex marked: gold times
    /// from another cut do not apply. Episodes absent from `durations`, or
    /// with no Plex duration, are scored.
    pub fn score_files(
        &self,
        candidates: &[(EpisodeKey, Candidate)],
        durations: &HashMap<EpisodeKey, i64>,
    ) -> HashMap<Kind, Score> {
        let other_release = |key: &EpisodeKey| {
            let (Some(d), Some(plex)) = (durations.get(key), self.plex_durations.get(key)) else {
                return false;
            };
            !plex.is_empty() && !plex.iter().any(|p| (p - d).abs() <= SAME_RELEASE_MS)
        };
        let mut by_key: HashMap<(&EpisodeKey, Kind), Vec<&Candidate>> = HashMap::new();
        for (key, c) in candidates {
            by_key.entry((key, c.kind)).or_default().push(c);
        }
        // Only seasons the candidates cover count: a run over one season
        // does not miss every other episode of the gold set.
        let seasons: HashSet<(&str, i64)> = candidates
            .iter()
            .map(|(key, _)| (key.0.as_str(), key.1))
            .collect();
        let mut out = HashMap::new();
        for kind in KINDS {
            let mut s = Score::default();
            let mut starts = Vec::new();
            let mut ends = Vec::new();
            let mut skip_ends = Vec::new();
            let gold = self
                .gold
                .iter()
                .filter(|((key, k), _)| *k == kind && seasons.contains(&(key.0.as_str(), key.1)));
            for ((key, k), gold) in gold {
                if other_release(key) {
                    s.other_release += 1;
                    continue;
                }
                s.gold += 1;
                let Some(found) = by_key.get(&(key, *k)) else {
                    s.missed += 1;
                    continue;
                };
                let best = pick_for(found, kind, gold.0);
                starts.push((best.start_ms - gold.0).abs());
                if let (Some(a), Some(b)) = (best.end_ms, gold.1) {
                    ends.push((a - b).abs());
                }
                if kind == Kind::Credits {
                    let post = by_key.get(&(key, Kind::PostCredits)).and_then(|ps| {
                        ps.iter()
                            .find(|p| best.end_ms.is_some_and(|e| (p.start_ms - e).abs() <= 1_000))
                    });
                    let skip = post.map_or(best.end_ms, |p| p.end_ms);
                    if let (Some(a), Some(b)) = (skip, gold.1) {
                        skip_ends.push((a - b).abs());
                    }
                }
            }
            s.start = Diffs::of(&starts);
            s.end = Diffs::of(&ends);
            s.skip_end = Diffs::of(&skip_ends);
            s.unknown = by_key
                .keys()
                .filter(|(key, k)| {
                    *k == kind
                        && self.universe.contains(*key)
                        && !self.known.contains(&((*key).clone(), kind))
                })
                .count();
            out.insert(kind, s);
        }
        out
    }
}

/// The candidate compared with the gold: for credits the one its source marks
/// final (else the last), for other kinds the one whose start is nearest.
fn pick_for<'a>(found: &[&'a Candidate], kind: Kind, gold_start: i64) -> &'a Candidate {
    if kind == Kind::Credits {
        if let Some(c) = found
            .iter()
            .filter(|c| c.is_final)
            .max_by_key(|c| c.start_ms)
        {
            return c;
        }
        return found.iter().max_by_key(|c| c.start_ms).expect("non-empty");
    }
    found
        .iter()
        .min_by_key(|c| (c.start_ms - gold_start).abs())
        .expect("non-empty")
}

/// One source's score for one kind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Score {
    /// Gold segments of this kind.
    pub gold: usize,
    /// Gold segments the source has nothing for.
    pub missed: usize,
    /// Start differences on the gold segments it has.
    pub start: Option<Diffs>,
    /// End differences, where both ends are known.
    pub end: Option<Diffs>,
    /// Credits only: where a skip lands, the credits end or, when a
    /// post-credits scene follows straight on, that scene's end. Gold sets
    /// mostly run the credits through the stinger to the end of the file.
    pub skip_end: Option<Diffs>,
    /// Episodes where the source has this kind and neither Plex nor IntroDB
    /// does: possible false positives, to check by hand.
    pub unknown: usize,
    /// Gold segments skipped because the scanned file is another release.
    pub other_release: usize,
}

/// Parses a candidates CSV for scoring:
/// `imdb_id,season,episode,kind,start_ms,end_ms[,is_final]` with a header row.
/// `kind` is a [`Kind`] name or `outro`; an empty `end_ms` is an open end.
pub fn parse_candidates_csv(
    text: &str,
    source: Source,
) -> Result<Vec<(EpisodeKey, Candidate)>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate().skip(1) {
        if line.trim().is_empty() {
            continue;
        }
        let n = i + 1;
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        if f.len() < 6 {
            return Err(format!("line {n}: {} fields, want at least 6", f.len()));
        }
        let int = |s: &str| {
            s.parse::<i64>()
                .map_err(|_| format!("line {n}: bad number {s:?}"))
        };
        let kind = if f[3] == "outro" {
            Kind::Credits
        } else {
            Kind::parse(f[3]).ok_or_else(|| format!("line {n}: bad kind {:?}", f[3]))?
        };
        let mut c = Candidate::new(
            source,
            kind,
            int(f[4])?,
            if f[5].is_empty() {
                None
            } else {
                Some(int(f[5])?)
            },
            1.0,
        );
        c.is_final = f.get(6).is_some_and(|v| matches!(*v, "1" | "true" | "t"));
        out.push(((f[0].to_string(), int(f[1])?, int(f[2])?), c));
    }
    Ok(out)
}

/// The optional `duration_ms` column (8th) of a candidates CSV, per episode.
pub fn parse_durations(text: &str) -> HashMap<EpisodeKey, i64> {
    let mut out = HashMap::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        if let (Some(imdb), Some(s), Some(e), Some(d)) = (
            f.first(),
            f.get(1).and_then(|v| v.parse().ok()),
            f.get(2).and_then(|v| v.parse().ok()),
            f.get(7).and_then(|v| v.parse::<i64>().ok()),
        ) {
            out.insert((imdb.to_string(), s, e), d);
        }
    }
    out
}

/// [`candidates_csv`] with each file's duration as an 8th column, for
/// [`Harness::score_files`].
pub fn candidates_csv_with_durations(
    candidates: &[(EpisodeKey, Candidate)],
    durations: &HashMap<EpisodeKey, i64>,
) -> String {
    let base = candidates_csv(candidates);
    let mut lines = base.lines();
    let mut s = format!("{},duration_ms\n", lines.next().unwrap_or_default());
    for (line, (key, _)) in lines.zip(candidates) {
        let d = durations
            .get(key)
            .map(|d| d.to_string())
            .unwrap_or_default();
        let _ = writeln!(s, "{line},{d}");
    }
    s
}

/// Writes candidates in the format [`parse_candidates_csv`] reads.
pub fn candidates_csv(candidates: &[(EpisodeKey, Candidate)]) -> String {
    let mut s = String::from("imdb_id,season,episode,kind,start_ms,end_ms,is_final\n");
    for ((imdb, season, episode), c) in candidates {
        let end = c.end_ms.map(|e| e.to_string()).unwrap_or_default();
        let _ = writeln!(
            s,
            "{imdb},{season},{episode},{},{},{end},{}",
            c.kind.as_str(),
            c.start_ms,
            u8::from(c.is_final)
        );
    }
    s
}

fn pct(n: usize, of: usize) -> String {
    if of == 0 {
        return "-".into();
    }
    format!("{:.1}%", 100.0 * n as f64 / of as f64)
}

fn share(v: f64) -> String {
    format!("{:.1}%", 100.0 * v)
}

/// The coverage and agreement tables (design 3.1) as Markdown.
pub fn report(h: &Harness) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "Episodes (Plex, series with an IMDb id): {}\n",
        h.episodes
    );
    let _ = writeln!(s, "| | Plex | IntroDB export | Either |");
    let _ = writeln!(s, "|---|---|---|---|");
    for kind in KINDS {
        let c = h.coverage.get(&kind).cloned().unwrap_or_default();
        let _ = writeln!(
            s,
            "| Episodes with {} | {} ({}) | {} ({}) | {} ({}) |",
            if kind == Kind::Intro {
                "an intro"
            } else {
                "credits"
            },
            c.plex,
            pct(c.plex, h.episodes),
            c.introdb,
            pct(c.introdb, h.episodes),
            c.either,
            pct(c.either, h.episodes),
        );
    }
    let _ = writeln!(
        s,
        "\nAgreement (Plex intro or final credits block vs IntroDB):\n"
    );
    let _ = writeln!(
        s,
        "| | Pairs | Median start diff | Start within 2 s | within 5 s | over 30 s | End median | End within 5 s | Gold |"
    );
    let _ = writeln!(s, "|---|---|---|---|---|---|---|---|---|");
    for kind in KINDS {
        let (start, end) = h.agreement(kind);
        let gold = h.gold.keys().filter(|(_, k)| *k == kind).count();
        match start {
            Some(d) => {
                let (em, e5) = end
                    .map(|e| (format!("{:.2} s", e.median_s), share(e.within_5s)))
                    .unwrap_or(("-".into(), "-".into()));
                let _ = writeln!(
                    s,
                    "| {} | {} | {:.2} s | {} | {} | {} | {em} | {e5} | {gold} |",
                    kind_label(kind),
                    d.n,
                    d.median_s,
                    share(d.within_2s),
                    share(d.within_5s),
                    share(d.over_30s),
                );
            }
            None => {
                let _ = writeln!(
                    s,
                    "| {} | 0 | - | - | - | - | - | - | 0 |",
                    kind_label(kind)
                );
            }
        }
    }
    s
}

/// One source's scores as Markdown.
pub fn score_report(name: &str, scores: &HashMap<Kind, Score>) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "Source `{name}` against the gold set:\n");
    let _ = writeln!(
        s,
        "| | Gold | Found | Missed | Start within 2 s | within 5 s | Start median | End within 5 s | Skip end within 5 s | Not in Plex or IntroDB |"
    );
    let _ = writeln!(s, "|---|---|---|---|---|---|---|---|---|---|");
    for kind in KINDS {
        let sc = scores.get(&kind).cloned().unwrap_or_default();
        let found = sc.gold - sc.missed;
        let (w2, w5, med) = sc
            .start
            .as_ref()
            .map(|d| {
                (
                    share(d.within_2s),
                    share(d.within_5s),
                    format!("{:.2} s", d.median_s),
                )
            })
            .unwrap_or(("-".into(), "-".into(), "-".into()));
        let e5 = sc
            .end
            .as_ref()
            .map(|d| share(d.within_5s))
            .unwrap_or("-".into());
        let k5 = sc
            .skip_end
            .as_ref()
            .map(|d| share(d.within_5s))
            .unwrap_or("-".into());
        let _ = writeln!(
            s,
            "| {} | {} | {} ({}) | {} | {w2} | {w5} | {med} | {e5} | {k5} | {} |",
            kind_label(kind),
            sc.gold,
            found,
            pct(found, sc.gold),
            sc.missed,
            sc.unknown,
        );
    }
    let skipped: usize = KINDS
        .iter()
        .filter_map(|k| scores.get(k))
        .map(|sc| sc.other_release)
        .sum();
    if skipped > 0 {
        let _ = writeln!(
            s,
            "\n{skipped} gold segments skipped: the scanned file is another release than Plex's."
        );
    }
    s
}

/// Up to `limit` Plex/IntroDB disagreements (largest start difference first),
/// with each scored source's nearest value, as Markdown.
pub fn disagreements(
    h: &Harness,
    sources: &[(String, Vec<(EpisodeKey, Candidate)>)],
    limit: usize,
) -> String {
    let mut bad: Vec<&Pair> = h
        .pairs
        .iter()
        .filter(|p| p.start_diff() > AGREE_MS)
        .collect();
    bad.sort_by(|a, b| b.start_diff().cmp(&a.start_diff()).then(a.key.cmp(&b.key)));
    let lookup: Vec<(&str, ByEpisode)> = sources
        .iter()
        .map(|(name, cands)| {
            let mut m: ByEpisode = HashMap::new();
            for (k, c) in cands {
                m.entry((k, c.kind)).or_default().push(c);
            }
            (name.as_str(), m)
        })
        .collect();

    let mut s = String::new();
    let total = bad.len();
    let _ = write!(
        s,
        "Disagreements over 5 s: {total} (showing {})\n\n",
        total.min(limit)
    );
    let _ = write!(s, "| Episode | Kind | Plex | IntroDB |");
    for (name, _) in &lookup {
        let _ = write!(s, " {name} |");
    }
    let _ = write!(s, "\n|---|---|---|---|");
    for _ in &lookup {
        let _ = write!(s, "---|");
    }
    s.push('\n');
    for p in bad.into_iter().take(limit) {
        let _ = write!(
            s,
            "| {} S{:02}E{:02} | {} | {} | {} |",
            p.key.0,
            p.key.1,
            p.key.2,
            kind_label(p.kind),
            span(p.plex.0, p.plex.1),
            span(p.introdb.0, p.introdb.1)
        );
        for (_, m) in &lookup {
            let v = m
                .get(&(&p.key, p.kind))
                .map(|found| {
                    let c = pick_for(found, p.kind, p.plex.0);
                    span(c.start_ms, c.end_ms)
                })
                .unwrap_or_else(|| "-".into());
            let _ = write!(s, " {v} |");
        }
        s.push('\n');
    }
    s
}

fn span(start: i64, end: Option<i64>) -> String {
    let secs = |ms: i64| format!("{:.1}", ms as f64 / 1000.0);
    match end {
        Some(e) => format!("{}-{} s", secs(start), secs(e)),
        None => format!("{}- s", secs(start)),
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Intro => "Intro",
        Kind::Recap => "Recap",
        Kind::Credits => "Credits",
        Kind::PostCredits => "Post-credits",
        Kind::Preview => "Preview",
    }
}
