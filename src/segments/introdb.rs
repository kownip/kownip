//! The IntroDB daily export (`https://data.introdb.app/latest/segments.csv.gz`,
//! ODbL 1.0). It feeds the gold set and the harness, and the product import
//! ([`super::community`]) uses the same parser.
//!
//! Columns: `imdb_id,is_movie,season,episode,segment,start_ms,end_ms,confidence,submission_count,updated_at`.
//! For a series row `imdb_id` is the series id. `segment` is `intro`, `recap`,
//! `outro` or `post-credits`; an empty `end_ms` means to the end of the file.

use std::collections::HashMap;
use std::io::Read;

use sha2::{Digest, Sha256};

use super::{Candidate, Kind, Source};

/// The attribution the ODbL asks for wherever the data is used.
pub const ATTRIBUTION: &str = "Contains data from IntroDB (introdb.app), available under the ODbL.";

const HEADER: &str =
    "imdb_id,is_movie,season,episode,segment,start_ms,end_ms,confidence,submission_count,updated_at";

/// An export problem.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("introdb export: {0}")]
    Message(String),
}

fn err(msg: impl Into<String>) -> Error {
    Error::Message(msg.into())
}

/// One export row.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub imdb_id: String,
    pub is_movie: bool,
    pub season: i64,
    pub episode: i64,
    pub kind: Kind,
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub confidence: f64,
    pub submission_count: i64,
}

impl Row {
    /// The row as a candidate.
    pub fn candidate(&self) -> Candidate {
        let mut c = Candidate::new(
            Source::Introdb,
            self.kind,
            self.start_ms,
            self.end_ms,
            self.confidence,
        );
        c.detail =
            Some(serde_json::json!({ "submission_count": self.submission_count }).to_string());
        c
    }
}

/// Checks `bytes` against the sha256 that `manifest.json` lists for `name`.
pub fn verify_sha256(bytes: &[u8], manifest_json: &str, name: &str) -> Result<(), Error> {
    let manifest: serde_json::Value =
        serde_json::from_str(manifest_json).map_err(|e| err(format!("manifest: {e}")))?;
    let want = manifest
        .get("files")
        .and_then(|f| f.as_array())
        .and_then(|files| {
            files
                .iter()
                .find(|f| f.get("name").and_then(|n| n.as_str()) == Some(name))
        })
        .and_then(|f| f.get("sha256"))
        .and_then(|s| s.as_str())
        .ok_or_else(|| err(format!("manifest lists no sha256 for {name}")))?;
    let got = hex(&Sha256::digest(bytes));
    if !got.eq_ignore_ascii_case(want) {
        return Err(err(format!("{name}: sha256 {got}, manifest says {want}")));
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Parses a gzipped export.
pub fn parse_gz(bytes: &[u8]) -> Result<Vec<Row>, Error> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_string(&mut text)
        .map_err(|e| err(format!("gunzip: {e}")))?;
    parse_csv(&text)
}

/// Parses the export's CSV text. Rows with a segment this model does not know
/// are skipped; a malformed row is an error naming its line.
pub fn parse_csv(text: &str) -> Result<Vec<Row>, Error> {
    let mut lines = text.lines();
    let header = lines.next().unwrap_or("").trim_start_matches('\u{feff}');
    if header.trim() != HEADER {
        return Err(err(format!("unexpected header {header:?}")));
    }
    let mut rows = Vec::new();
    for (i, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let n = i + 2;
        let f: Vec<&str> = line.split(',').collect();
        if f.len() != 10 {
            return Err(err(format!("line {n}: {} fields, want 10", f.len())));
        }
        let kind = match f[4] {
            "intro" => Kind::Intro,
            "recap" => Kind::Recap,
            "outro" => Kind::Credits,
            "post-credits" | "post_credits" => Kind::PostCredits,
            "preview" => Kind::Preview,
            _ => continue,
        };
        let int = |s: &str, what: &str| -> Result<i64, Error> {
            s.parse::<i64>()
                .map_err(|_| err(format!("line {n}: bad {what} {s:?}")))
        };
        rows.push(Row {
            imdb_id: f[0].to_string(),
            is_movie: matches!(f[1], "t" | "true" | "1"),
            season: int(f[2], "season")?,
            episode: int(f[3], "episode")?,
            kind,
            start_ms: int(f[5], "start_ms")?,
            end_ms: if f[6].is_empty() {
                None
            } else {
                Some(int(f[6], "end_ms")?)
            },
            confidence: f[7]
                .parse::<f64>()
                .map_err(|_| err(format!("line {n}: bad confidence {:?}", f[7])))?,
            submission_count: if f[8].is_empty() {
                0
            } else {
                int(f[8], "submission_count")?
            },
        });
    }
    Ok(rows)
}

/// The key an episode is looked up by: series IMDb id, season, episode.
pub type EpisodeKey = (String, i64, i64);

/// The export, indexed for lookup.
#[derive(Debug, Default)]
pub struct Index {
    episodes: HashMap<EpisodeKey, Vec<Row>>,
    movies: HashMap<String, Vec<Row>>,
}

impl Index {
    /// Indexes `rows`.
    pub fn new(rows: Vec<Row>) -> Index {
        let mut index = Index::default();
        for row in rows {
            if row.is_movie {
                index
                    .movies
                    .entry(row.imdb_id.clone())
                    .or_default()
                    .push(row);
            } else {
                let key = (row.imdb_id.clone(), row.season, row.episode);
                index.episodes.entry(key).or_default().push(row);
            }
        }
        index
    }

    /// The rows of an episode.
    pub fn episode(&self, series_imdb: &str, season: i64, episode: i64) -> &[Row] {
        self.episodes
            .get(&(series_imdb.to_string(), season, episode))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// The rows of a movie.
    pub fn movie(&self, imdb: &str) -> &[Row] {
        self.movies.get(imdb).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Every episode key and its rows.
    pub fn episodes(&self) -> impl Iterator<Item = (&EpisodeKey, &Vec<Row>)> {
        self.episodes.iter()
    }
}
