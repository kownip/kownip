//! Reads intro and credits markers from a copy of a Plex database
//! (`com.plexapp.plugins.library.db`). A dev tool for the gold set and the
//! harness, not a product source: Plex candidates are never resolved.
//!
//! Plex keeps markers on the metadata item (the episode or movie), not on a
//! file: a marker row is a `taggings` row joined to a `tags` row with
//! `tag_type = 12`, `taggings.text` is `intro` or `credits`, and the offsets
//! are milliseconds. The last credits block has `"pv:final":"1"` in
//! `extra_data`. So the importer matches each of the item's files to a moss
//! file by path and size, and trusts the markers only when Plex's duration
//! is within 1 s of moss's.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OpenFlags};
use unicode_normalization::UnicodeNormalization;

use super::{Candidate, Kind, Source};

/// Confidence of a Plex marker on a file that matched by path, size and
/// duration.
pub const MATCHED_CONFIDENCE: f64 = 0.8;

/// Confidence of a Plex marker whose file matched by path only (size or
/// duration differ: Plex may have analysed an older copy).
pub const STALE_CONFIDENCE: f64 = 0.2;

/// How far Plex's duration may be from moss's for a full match.
const DURATION_SLACK_MS: i64 = 1_000;

/// A Plex database problem.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("plex database: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

/// An episode or a movie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Movie,
    Episode,
}

/// One marker.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Marker {
    pub kind: Kind,
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub is_final: bool,
}

/// One file of an item.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub path: String,
    pub size: i64,
    pub duration_ms: Option<i64>,
}

/// A Plex episode or movie with its markers and files.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: i64,
    pub kind: ItemKind,
    /// IMDb ids of the series (episodes) or the movie, without `imdb://`.
    pub imdb_ids: Vec<String>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub markers: Vec<Marker>,
    pub parts: Vec<Part>,
}

/// Reads every episode and movie, read-only. Use a copy: Plex holds a write
/// lock on the live file.
pub fn read(path: &Path) -> Result<Vec<Item>, Error> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    read_conn(&conn)
}

/// [`read`] on an open connection (tests build a fixture in memory).
pub fn read_conn(conn: &Connection) -> Result<Vec<Item>, Error> {
    let mut imdb: HashMap<i64, Vec<String>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT tg.metadata_item_id, t.tag FROM taggings tg JOIN tags t ON t.id = tg.tag_id \
             WHERE t.tag LIKE 'imdb://%'",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (id, tag) = row?;
            let id_list = imdb.entry(id).or_default();
            let value = tag.trim_start_matches("imdb://").to_string();
            if !id_list.contains(&value) {
                id_list.push(value);
            }
        }
    }

    let mut markers: HashMap<i64, Vec<Marker>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT tg.metadata_item_id, tg.text, tg.time_offset, tg.end_time_offset, tg.extra_data \
             FROM taggings tg JOIN tags t ON t.id = tg.tag_id WHERE t.tag_type = 12",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (id, text, start, end, extra) = row?;
            let kind = match text.as_deref() {
                Some("intro") => Kind::Intro,
                Some("credits") => Kind::Credits,
                _ => continue,
            };
            let Some(start_ms) = start else { continue };
            let marker = Marker {
                kind,
                start_ms,
                end_ms: end,
                is_final: kind == Kind::Credits && is_final(extra.as_deref()),
            };
            let list = markers.entry(id).or_default();
            if !list.contains(&marker) {
                list.push(marker);
            }
        }
    }

    let mut parts: HashMap<i64, Vec<Part>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT mi.metadata_item_id, mp.file, mp.size, COALESCE(mp.duration, mi.duration) \
             FROM media_parts mp JOIN media_items mi ON mi.id = mp.media_item_id \
             WHERE mp.deleted_at IS NULL AND mi.deleted_at IS NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Option<i64>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })?;
        for row in rows {
            let (id, file, size, duration) = row?;
            let Some(id) = id else { continue };
            parts.entry(id).or_default().push(Part {
                path: file.unwrap_or_default(),
                size: size.unwrap_or(0),
                duration_ms: duration,
            });
        }
    }

    let mut items = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT it.id, it.metadata_type, se.\"index\", it.\"index\", se.parent_id \
         FROM metadata_items it LEFT JOIN metadata_items se ON se.id = it.parent_id \
         WHERE it.metadata_type IN (1, 4) ORDER BY it.id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, Option<i64>>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<i64>>(4)?,
        ))
    })?;
    for row in rows {
        let (id, metadata_type, season, episode, show) = row?;
        let (kind, imdb_owner, season, episode) = if metadata_type == 1 {
            (ItemKind::Movie, Some(id), None, None)
        } else {
            (ItemKind::Episode, show, season, episode)
        };
        items.push(Item {
            id,
            kind,
            imdb_ids: imdb_owner
                .and_then(|o| imdb.get(&o).cloned())
                .unwrap_or_default(),
            season,
            episode,
            markers: markers.remove(&id).unwrap_or_default(),
            parts: parts.remove(&id).unwrap_or_default(),
        });
    }
    Ok(items)
}

/// Whether a marker's `extra_data` flags the last credits block. Plex writes
/// JSON (`{"pv:final":"1",...}`); an older form is URL-encoded
/// (`pv%3Afinal=1&...`).
fn is_final(extra: Option<&str>) -> bool {
    let Some(extra) = extra else { return false };
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(extra) {
        if let Some(f) = v.get("pv:final") {
            return f.as_str() == Some("1") || f.as_i64() == Some(1) || f.as_bool() == Some(true);
        }
        return false;
    }
    extra.contains("pv%3Afinal=1") || extra.contains("pv:final=1")
}

/// A moss file the importer can match.
#[derive(Clone, Debug, PartialEq)]
pub struct MossFile {
    pub file_id: String,
    /// Absolute path: library root joined with the relative path.
    pub path: String,
    pub size: i64,
    pub duration_ms: Option<i64>,
}

/// A path prefix rewrite from Plex's view to moss's (`/data/tv` to
/// `/mnt/media/tv`). The first matching prefix wins.
#[derive(Clone, Debug, PartialEq)]
pub struct PathMap {
    pub plex: String,
    pub moss: String,
}

impl PathMap {
    /// Parses `PLEX_PREFIX=LOCAL_PREFIX`.
    pub fn parse(s: &str) -> Option<PathMap> {
        let (plex, moss) = s.split_once('=')?;
        Some(PathMap {
            plex: plex.to_string(),
            moss: moss.to_string(),
        })
    }
}

/// What an import found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Plex files of items that have markers.
    pub parts: usize,
    /// Of those, files with an empty path (skipped).
    pub empty_path: usize,
    /// Files whose path more than one Plex item claims (skipped).
    pub duplicate_path: usize,
    /// Files with no moss file at that path.
    pub unmatched: usize,
    /// Files matched by path, size and duration.
    pub matched: usize,
    /// Files matched by path only (size or duration differ); low confidence.
    pub stale: usize,
}

/// The candidates for one moss file.
#[derive(Clone, Debug, PartialEq)]
pub struct FileCandidates {
    pub file_id: String,
    pub candidates: Vec<Candidate>,
}

/// Matches the markers of `items` to `files`.
pub fn match_files(
    items: &[Item],
    files: &[MossFile],
    maps: &[PathMap],
) -> (Vec<FileCandidates>, Stats) {
    let by_path: HashMap<String, &MossFile> =
        files.iter().map(|f| (normalise(&f.path), f)).collect();

    // A path claimed by two Plex items is ambiguous.
    let mut owners: HashMap<String, HashSet<i64>> = HashMap::new();
    for item in items {
        for part in item.parts.iter().filter(|p| !p.path.is_empty()) {
            owners
                .entry(normalise(&map_path(&part.path, maps)))
                .or_default()
                .insert(item.id);
        }
    }

    let mut stats = Stats::default();
    let mut out = Vec::new();
    for item in items.iter().filter(|i| !i.markers.is_empty()) {
        for part in &item.parts {
            stats.parts += 1;
            if part.path.is_empty() {
                stats.empty_path += 1;
                continue;
            }
            let key = normalise(&map_path(&part.path, maps));
            if owners.get(&key).is_some_and(|o| o.len() > 1) {
                stats.duplicate_path += 1;
                continue;
            }
            let Some(file) = by_path.get(&key) else {
                stats.unmatched += 1;
                continue;
            };
            let same_duration = match (part.duration_ms, file.duration_ms) {
                (Some(p), Some(m)) => (p - m).abs() <= DURATION_SLACK_MS,
                _ => false,
            };
            let fresh = part.size == file.size && same_duration;
            if fresh {
                stats.matched += 1;
            } else {
                stats.stale += 1;
            }
            let confidence = if fresh {
                MATCHED_CONFIDENCE
            } else {
                STALE_CONFIDENCE
            };
            let candidates = item
                .markers
                .iter()
                .map(|m| {
                    let mut c =
                        Candidate::new(Source::Plex, m.kind, m.start_ms, m.end_ms, confidence);
                    c.is_final = m.is_final;
                    c.ref_duration_ms = part.duration_ms;
                    c.detail = Some(
                        serde_json::json!({ "plex_item": item.id, "stale": !fresh }).to_string(),
                    );
                    c
                })
                .collect();
            out.push(FileCandidates {
                file_id: file.file_id.clone(),
                candidates,
            });
        }
    }
    (out, stats)
}

fn map_path(path: &str, maps: &[PathMap]) -> String {
    for m in maps {
        if let Some(rest) = path.strip_prefix(&m.plex) {
            return format!("{}{}", m.moss, rest);
        }
    }
    path.to_string()
}

/// Unicode NFC, so a path written by macOS (NFD) matches one from Linux.
fn normalise(path: &str) -> String {
    path.nfc().collect()
}
