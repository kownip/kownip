//! Compares `moss::release::parse` with the labels Sonarr and Radarr gave the
//! same names. Shared by the corpus test and the `release_eval` example.

use std::collections::BTreeMap;

use moss::release::{parse, Parsed};
use serde_json::Value;

/// One field's agreement count.
#[derive(Default, Debug, Clone)]
pub struct Score {
    pub checked: usize,
    pub agreed: usize,
    pub misses: Vec<String>,
}

impl Score {
    pub fn rate(&self) -> f64 {
        if self.checked == 0 {
            1.0
        } else {
            self.agreed as f64 / self.checked as f64
        }
    }
    fn add(&mut self, ok: bool, line: impl FnOnce() -> String) {
        self.checked += 1;
        if ok {
            self.agreed += 1;
        } else if self.misses.len() < 100_000 {
            self.misses.push(line());
        }
    }
}

/// Sonarr's names for two qualities differ from ours.
pub fn arr_quality(q: &str) -> &str {
    match q {
        "Bluray-1080p Remux" => "Remux-1080p",
        "Bluray-2160p Remux" => "Remux-2160p",
        other => other,
    }
}

/// Lower case, letters and digits only, without a leading "the" and with
/// "and" and "&" removed: how titles are matched.
pub fn clean_title(s: &str) -> String {
    let s = moss::search::normalize::fold(s);
    let mut words: Vec<String> = s
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(|w| w.replace('\'', "").to_lowercase())
        .filter(|w| w != "and" && w != "a" && w != "an" && w != "of")
        .collect();
    if words.first().is_some_and(|w| w == "the") {
        words.remove(0);
    }
    words.concat()
}

fn nums(v: &Value, key: &str) -> Vec<u32> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_u64().map(|n| n as u32))
                .collect()
        })
        .unwrap_or_default()
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// Scores of every field over a list of labelled names.
pub fn score_all(rows: &[Value]) -> BTreeMap<&'static str, Score> {
    let mut out: BTreeMap<&'static str, Score> = BTreeMap::new();
    for row in rows {
        let Some(name) = s(row, "title") else {
            continue;
        };
        let p = parse(name);
        score_row(&mut out, row, name, &p);
    }
    out
}

fn score_row(out: &mut BTreeMap<&'static str, Score>, row: &Value, name: &str, p: &Parsed) {
    let src = s(row, "src").unwrap_or("");
    let live = src.ends_with("_live");
    let file = src.ends_with("_file");
    let show = (src.starts_with("sonarr")) as u8;
    // Quality. File names were labelled at import, maybe from the file itself.
    if let Some(q) = s(row, "q").filter(|q| *q != "Unknown" && !(file && p.junk.is_some())) {
        let key = if file { "quality(file)" } else { "quality" };
        let ok = arr_quality(q) == p.quality.name();
        out.entry(key)
            .or_default()
            .add(ok, || format!("{q}\t{}\t{name}", p.quality));
    }
    // Junk: arr grabbed or found the name, so it is not junk.
    out.entry("not-junk")
        .or_default()
        .add(p.junk.is_none(), || format!("{:?}\t{name}", p.junk));
    // Revision.
    if let Some(rev) = row.get("rev").filter(|r| r.is_object()) {
        let v = rev.get("version").and_then(Value::as_u64).unwrap_or(1) as u8;
        let rp = rev
            .get("isRepack")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !file {
            out.entry("revision").or_default().add(
                v == p.revision.version && rp == p.revision.repack,
                || {
                    format!(
                        "v{v} repack={rp}\tv{} repack={}\t{name}",
                        p.revision.version, p.revision.repack
                    )
                },
            );
        }
    }
    // Group.
    if let Some(g) = s(row, "group").filter(|g| !g.is_empty()) {
        let ok = p
            .group
            .as_deref()
            .is_some_and(|x| x.eq_ignore_ascii_case(g));
        out.entry("group")
            .or_default()
            .add(ok, || format!("{g}\t{:?}\t{name}", p.group));
    }
    // Episodes, from the live search (arr's own parse).
    if live && show == 1 {
        let full = row
            .get("fullSeason")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let season = row
            .get("seasonNumber")
            .and_then(Value::as_u64)
            .map(|n| n as u32);
        let eps = nums(row, "episodeNumbers");
        let abs = nums(row, "absoluteEpisodeNumbers");
        // Sonarr reads a year as season and episode (`2026` as S20E26) when
        // nothing else fits: not a label to test against.
        let from_year = match (season, eps.as_slice()) {
            (Some(sn), [e]) => name.contains(&format!("{sn}{e:02}")) && sn >= 19,
            (Some(sn), _) => sn >= 1000,
            _ => false,
        };
        if from_year || row.get("unparsed").is_some() {
            return;
        }
        let ok = if full {
            p.episodes.full_season && season.is_some_and(|sn| p.episodes.seasons.contains(&sn))
        } else if !eps.is_empty() {
            p.episodes.episodes == eps
                && season.is_some_and(|sn| p.episodes.seasons.first() == Some(&sn))
        } else if !abs.is_empty() {
            p.episodes.absolute == abs
        } else {
            true
        };
        out.entry("episodes(live)").or_default().add(ok, || {
            format!(
                "full={full} s={season:?} e={eps:?} a={abs:?}\t{:?}\t{name}",
                p.episodes
            )
        });
        if let Some(t) = s(row, "seriesTitle") {
            // Sonarr keeps the year in the series title (`Shogun 2024`).
            let with_year = format!(
                "{} {}",
                p.title,
                p.year.map(|y| y.to_string()).unwrap_or_default()
            );
            let ok = clean_title(t) == clean_title(&p.title)
                || clean_title(t) == clean_title(&with_year);
            out.entry("title(live)")
                .or_default()
                .add(ok, || format!("{t}\t{}\t{name}", p.title));
        }
    }
    // Episodes, from history (episodes linked to the grab).
    if src == "sonarr" && row.get("series_type").and_then(Value::as_u64) == Some(0) {
        let seasons = nums(row, "seasons");
        let eps = nums(row, "episodes");
        // An absolute number cannot be checked against season numbering.
        let absolute_only = p.episodes.seasons.is_empty() && !p.episodes.absolute.is_empty();
        if seasons.len() == 1 && !eps.is_empty() && !absolute_only {
            let ok = if eps.len() > 3 {
                // Many episodes: a season pack, or a long multi-episode file.
                p.episodes.seasons == seasons
                    && (p.episodes.full_season || p.episodes.episodes == eps)
            } else {
                p.episodes.seasons == seasons && p.episodes.episodes == eps
            };
            out.entry("episodes(history)").or_default().add(ok, || {
                format!(
                    "s={seasons:?} e={eps:?}\t{:?} {:?}\t{name}",
                    p.episodes.seasons, p.episodes.episodes
                )
            });
        }
        if let Some(t) = s(row, "series") {
            let ok = clean_title(t).starts_with(&clean_title(&p.title)) && !p.title.is_empty()
                || clean_title(&p.title).starts_with(&clean_title(t));
            out.entry("title(history)")
                .or_default()
                .add(ok, || format!("{t}\t{}\t{name}", p.title));
        }
    }
    // Movies.
    if src.starts_with("radarr") && !file {
        if let Some(y) = row
            .get("movie_year")
            .and_then(Value::as_u64)
            .or_else(|| row.get("year").and_then(Value::as_u64))
            .filter(|y| *y > 0)
        {
            let ok = p.year.map(u64::from) == Some(y)
                || p.year.map(u64::from) == Some(y + 1)
                || p.year.map(u64::from) == Some(y - 1);
            out.entry("year(movie)")
                .or_default()
                .add(ok, || format!("{y}\t{:?}\t{name}", p.year));
        }
        let label = s(row, "movie").map(str::to_string).or_else(|| {
            row.get("movieTitles")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        if let Some(t) = label {
            let ok = clean_title(&t) == clean_title(&p.title)
                || p.alt_titles
                    .iter()
                    .any(|a| clean_title(a) == clean_title(&t));
            out.entry("title(movie)")
                .or_default()
                .add(ok, || format!("{t}\t{}\t{name}", p.title));
        }
    }
}
