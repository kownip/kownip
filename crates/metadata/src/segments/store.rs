//! `segment_sources` and `media_segments`, and the import and resolve passes
//! that fill them.

use std::path::Path;

use moss_platform::db::{Db, DbRef, Error, Row};
use moss_platform::timestamp::Timestamp;

use super::introdb::{self, EpisodeKey};
use super::plex::{self, MossFile, PathMap};
use super::resolve::resolve;
use super::{chapters, content_key, Candidate, Kind, Segment, Source};

type Result<T> = std::result::Result<T, Error>;

/// A video file with what the segment passes need.
#[derive(Clone, Debug, PartialEq)]
pub struct FileInfo {
    pub file_id: String,
    pub path: String,
    pub size: i64,
    pub duration_ms: Option<i64>,
}

impl FileInfo {
    /// The content key, when the file has a probed duration.
    pub fn content_key(&self) -> Option<String> {
        self.duration_ms.map(|d| content_key(self.size, d))
    }
}

/// An episode file with the key the community databases use.
#[derive(Clone, Debug, PartialEq)]
pub struct EpisodeFile {
    pub file: FileInfo,
    pub key: EpisodeKey,
}

/// A movie file with its IMDb id.
#[derive(Clone, Debug, PartialEq)]
pub struct MovieFile {
    pub file: FileInfo,
    pub imdb: String,
}

fn bad(column: &str, value: &str) -> Error {
    Error::Message(format!("segments: bad {column} {value:?}"))
}

fn file_info(row: &Row) -> Result<FileInfo> {
    let root: String = row.get("root_path")?;
    let rel: String = row.get("rel_path")?;
    Ok(FileInfo {
        file_id: row.get("file_id")?,
        path: Path::new(&root).join(rel).to_string_lossy().into_owned(),
        size: row.get("size")?,
        duration_ms: row.get("duration_ms")?,
    })
}

const FILE_COLUMNS: &str = "vf.id AS file_id, l.root_path, vf.rel_path, vf.size, vf.duration_ms";

/// One file, if it exists and is not removed.
pub async fn file(db: &Db, file_id: &str) -> Result<Option<FileInfo>> {
    let row = db
        .query(&format!(
            "SELECT {FILE_COLUMNS} FROM video_files vf JOIN libraries l ON l.id = vf.library_id \
             WHERE vf.id = ? AND vf.removed_at IS NULL"
        ))
        .bind(file_id)
        .fetch_optional(db)
        .await?;
    row.as_ref().map(file_info).transpose()
}

/// A detection target in words, as a job's subject names it (the words title
/// searches use): "Severance", "Severance · Season 2" ("Severance · Specials"
/// for season 0), "Dune (2021)", and for a file its episode
/// ("Severance · S02E04") or film. `None` when the row does not exist.
/// `kind` is `series`, `season`, `movie` or `file`.
pub async fn subject(db: &Db, kind: &str, id: &str) -> Result<Option<String>> {
    let one = |sql: &'static str| db.query(sql).bind(id.to_string());
    match kind {
        "series" => {
            let row = one("SELECT title FROM series WHERE id = ?")
                .fetch_optional(db)
                .await?;
            row.map(|r| r.get::<String>("title").map(|t| t.trim().to_string()))
                .transpose()
        }
        "season" => {
            let row = one(
                "SELECT s.title AS title, se.number AS number FROM seasons se \
                 JOIN series s ON s.id = se.series_id WHERE se.id = ?",
            )
            .fetch_optional(db)
            .await?;
            let Some(r) = row else { return Ok(None) };
            let number: i64 = r.get("number")?;
            let season = if number == 0 {
                "Specials".to_string()
            } else {
                format!("Season {number}")
            };
            Ok(Some(format!(
                "{} · {season}",
                r.get::<String>("title")?.trim()
            )))
        }
        "movie" => movie_subject(db, id).await,
        "file" => {
            let row = one(
                "SELECT owner_kind, owner_id FROM video_files WHERE id = ? AND removed_at IS NULL",
            )
            .fetch_optional(db)
            .await?;
            let Some(r) = row else { return Ok(None) };
            let owner_id: String = r.get("owner_id")?;
            if r.get::<String>("owner_kind")? == "movie" {
                return movie_subject(db, &owner_id).await;
            }
            let row = db
                .query(
                    "SELECT s.title AS title, se.number AS season, e.number AS episode FROM episodes e \
                     JOIN seasons se ON se.id = e.season_id JOIN series s ON s.id = e.series_id WHERE e.id = ?",
                )
                .bind(owner_id)
                .fetch_optional(db)
                .await?;
            let Some(r) = row else { return Ok(None) };
            let (season, episode): (i64, i64) = (r.get("season")?, r.get("episode")?);
            Ok(Some(format!(
                "{} · S{season:02}E{episode:02}",
                r.get::<String>("title")?.trim()
            )))
        }
        _ => Ok(None),
    }
}

/// A film in words: "Dune (2021)", the title alone without a year.
async fn movie_subject(db: &Db, id: &str) -> Result<Option<String>> {
    let row = db
        .query("SELECT title, year FROM movies WHERE id = ?")
        .bind(id.to_string())
        .fetch_optional(db)
        .await?;
    let Some(r) = row else { return Ok(None) };
    let title = r.get::<String>("title")?.trim().to_string();
    Ok(Some(
        match r.get::<Option<i64>>("year")?.filter(|y| *y > 0) {
            Some(year) => format!("{title} ({year})"),
            None => title,
        },
    ))
}

/// A file's stored probe (`media_info` JSON), if it has one.
pub async fn media_info(db: &Db, file_id: &str) -> Result<Option<String>> {
    let row = db
        .query("SELECT media_info FROM video_file_media WHERE file_id = ?")
        .bind(file_id)
        .fetch_optional(db)
        .await?;
    Ok(row.and_then(|r| r.get::<Option<String>>("media_info").ok().flatten()))
}

/// Every present file.
pub async fn files(db: &Db) -> Result<Vec<FileInfo>> {
    let rows = db
        .query(&format!(
            "SELECT {FILE_COLUMNS} FROM video_files vf JOIN libraries l ON l.id = vf.library_id \
             WHERE vf.removed_at IS NULL ORDER BY vf.id"
        ))
        .fetch_all(db)
        .await?;
    rows.iter().map(file_info).collect()
}

/// Every present episode file whose series has an IMDb id.
pub async fn episode_files(db: &Db) -> Result<Vec<EpisodeFile>> {
    let rows = db
        .query(&format!(
            "SELECT {FILE_COLUMNS}, x.external_id AS imdb, s.number AS season, e.number AS episode \
             FROM video_files vf \
             JOIN libraries l ON l.id = vf.library_id \
             JOIN episodes e ON e.id = vf.owner_id \
             JOIN seasons s ON s.id = e.season_id \
             JOIN external_ids x ON x.owner_kind = 'series' AND x.owner_id = e.series_id \
                AND x.provider = 'imdb' \
             WHERE vf.owner_kind = 'episode' AND vf.removed_at IS NULL ORDER BY vf.id"
        ))
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|r| {
            Ok(EpisodeFile {
                file: file_info(r)?,
                key: (r.get("imdb")?, r.get("season")?, r.get("episode")?),
            })
        })
        .collect()
}

/// Every present movie file whose movie has an IMDb id.
pub async fn movie_files(db: &Db) -> Result<Vec<MovieFile>> {
    let rows = db
        .query(&format!(
            "SELECT {FILE_COLUMNS}, x.external_id AS imdb FROM video_files vf \
             JOIN libraries l ON l.id = vf.library_id \
             JOIN external_ids x ON x.owner_kind = 'movie' AND x.owner_id = vf.owner_id \
                AND x.provider = 'imdb' \
             WHERE vf.owner_kind = 'movie' AND vf.removed_at IS NULL ORDER BY vf.id"
        ))
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|r| {
            Ok(MovieFile {
                file: file_info(r)?,
                imdb: r.get("imdb")?,
            })
        })
        .collect()
}

/// Replaces every candidate `source` gave for a file with `candidates`.
pub async fn replace_candidates(
    db: &Db,
    file_id: &str,
    content_key: &str,
    source: Source,
    candidates: &[Candidate],
) -> Result<()> {
    let now = Timestamp::now().0;
    let mut tx = db.begin().await?;
    db.query("DELETE FROM segment_sources WHERE file_id = ? AND source = ?")
        .bind(file_id)
        .bind(source.as_str())
        .execute_tx(&mut tx)
        .await?;
    for c in candidates {
        db.query(
            "INSERT INTO segment_sources (id, file_id, content_key, source, kind, start_ms, end_ms, \
             is_final, confidence, ref_duration_ms, detail, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(moss_catalog::new_id())
        .bind(file_id)
        .bind(content_key)
        .bind(source.as_str())
        .bind(c.kind.as_str())
        .bind(c.start_ms)
        .bind(c.end_ms)
        .bind(c.is_final)
        .bind(c.confidence)
        .bind(c.ref_duration_ms)
        .bind(c.detail.clone())
        .bind(now)
        .execute_tx(&mut tx)
        .await?;
    }
    tx.commit().await
}

/// A stored candidate with the content key it was made for.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredCandidate {
    pub content_key: String,
    pub candidate: Candidate,
}

/// Every candidate of a file, stale ones included.
pub async fn candidates(db: &Db, file_id: &str) -> Result<Vec<StoredCandidate>> {
    let rows = db
        .query(
            "SELECT content_key, source, kind, start_ms, end_ms, is_final, confidence, \
             ref_duration_ms, detail FROM segment_sources WHERE file_id = ? \
             ORDER BY source, kind, start_ms",
        )
        .bind(file_id)
        .fetch_all(db)
        .await?;
    rows.iter().map(stored_candidate).collect()
}

fn stored_candidate(r: &Row) -> Result<StoredCandidate> {
    let source: String = r.get("source")?;
    let kind: String = r.get("kind")?;
    Ok(StoredCandidate {
        content_key: r.get("content_key")?,
        candidate: Candidate {
            source: Source::parse(&source).ok_or_else(|| bad("source", &source))?,
            kind: Kind::parse(&kind).ok_or_else(|| bad("kind", &kind))?,
            start_ms: r.get("start_ms")?,
            end_ms: r.get("end_ms")?,
            is_final: r.get("is_final")?,
            confidence: r.get("confidence")?,
            ref_duration_ms: r.get("ref_duration_ms")?,
            detail: r.get("detail")?,
        },
    })
}

/// What the planner weighs community data with, by file id, stale ones
/// included: every community candidate (IntroDB, TheIntroDB, AniSkip) and
/// every detected intro (to check the community intros against).
pub async fn trust_candidates(
    db: &Db,
) -> Result<std::collections::HashMap<String, Vec<StoredCandidate>>> {
    let rows = db
        .query(
            "SELECT file_id, content_key, source, kind, start_ms, end_ms, is_final, confidence, \
             ref_duration_ms, detail FROM segment_sources \
             WHERE source IN ('introdb', 'theintrodb', 'aniskip') \
             OR (kind = 'intro' AND source IN ('fingerprint', 'visual', 'subtitle'))",
        )
        .fetch_all(db)
        .await?;
    let mut out: std::collections::HashMap<String, Vec<StoredCandidate>> = Default::default();
    for r in &rows {
        let file_id: String = r.get("file_id")?;
        out.entry(file_id).or_default().push(stored_candidate(r)?);
    }
    Ok(out)
}

/// The resolved segments of a file, stale ones included (compare
/// `content_key` with the file's to tell).
pub async fn segments(db: &Db, file_id: &str) -> Result<Vec<(String, Segment)>> {
    let rows = db
        .query(
            "SELECT content_key, kind, start_ms, end_ms, is_final, source, confidence, locked \
             FROM media_segments WHERE file_id = ? ORDER BY start_ms, kind",
        )
        .bind(file_id)
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|r| {
            let source: String = r.get("source")?;
            let kind: String = r.get("kind")?;
            Ok((
                r.get("content_key")?,
                Segment {
                    kind: Kind::parse(&kind).ok_or_else(|| bad("kind", &kind))?,
                    start_ms: r.get("start_ms")?,
                    end_ms: r.get("end_ms")?,
                    is_final: r.get("is_final")?,
                    source: Source::parse(&source).ok_or_else(|| bad("source", &source))?,
                    confidence: r.get("confidence")?,
                    locked: r.get("locked")?,
                },
            ))
        })
        .collect()
}

/// Resolves one file from its current candidates and writes the result,
/// keeping locked segments of the current content key. Candidates and locked
/// rows of another content key are stale and ignored. A file with no probed
/// duration gets no segments.
pub async fn resolve_file(db: &Db, file_id: &str) -> Result<Vec<Segment>> {
    let Some(info) = file(db, file_id).await? else {
        return Ok(Vec::new());
    };
    let (Some(duration), Some(key)) = (info.duration_ms, info.content_key()) else {
        return Ok(Vec::new());
    };
    let current: Vec<Candidate> = candidates(db, file_id)
        .await?
        .into_iter()
        .filter(|c| c.content_key == key)
        .map(|c| c.candidate)
        .collect();
    let kinds = locked_kinds(db, file_id, &key).await?;
    let locked: Vec<Segment> = segments(db, file_id)
        .await?
        .into_iter()
        .filter(|(k, s)| *k == key && s.locked)
        .map(|(_, s)| s)
        .collect();
    let resolved = resolve(&current, duration, &kinds, &locked);

    let now = Timestamp::now().0;
    let mut tx = db.begin().await?;
    db.query("DELETE FROM segment_locks WHERE file_id = ? AND content_key <> ?")
        .bind(file_id)
        .bind(key.as_str())
        .execute_tx(&mut tx)
        .await?;
    db.query("DELETE FROM media_segments WHERE file_id = ? AND (locked = ? OR content_key <> ?)")
        .bind(file_id)
        .bind(false)
        .bind(key.as_str())
        .execute_tx(&mut tx)
        .await?;
    for s in resolved.iter().filter(|s| !s.locked) {
        db.query(
            "INSERT INTO media_segments (id, file_id, content_key, kind, start_ms, end_ms, is_final, \
             source, confidence, locked, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(moss_catalog::new_id())
        .bind(file_id)
        .bind(key.as_str())
        .bind(s.kind.as_str())
        .bind(s.start_ms)
        .bind(s.end_ms)
        .bind(s.is_final)
        .bind(s.source.as_str())
        .bind(s.confidence)
        .bind(false)
        .bind(now)
        .execute_tx(&mut tx)
        .await?;
    }
    tx.commit().await?;
    Ok(resolved)
}

/// Resolves every present file. Returns how many files have a segment.
pub async fn resolve_all(db: &Db) -> Result<usize> {
    let mut with_segments = 0;
    for f in files(db).await? {
        if !resolve_file(db, &f.file_id).await?.is_empty() {
            with_segments += 1;
        }
    }
    Ok(with_segments)
}

/// Writes chapter candidates for every present, probed file from its stored
/// `media_info`. Returns how many files have a chapter candidate.
pub async fn import_chapters(db: &Db) -> Result<usize> {
    let rows = db
        .query(
            "SELECT f.id, f.size, f.duration_ms, m.media_info FROM video_files f \
             JOIN video_file_media m ON m.file_id = f.id \
             WHERE f.removed_at IS NULL AND f.duration_ms IS NOT NULL",
        )
        .fetch_all(db)
        .await?;
    let mut with_chapters = 0;
    for r in &rows {
        let file_id: String = r.get("id")?;
        let key = content_key(r.get("size")?, r.get("duration_ms")?);
        let info: String = r.get("media_info")?;
        let found = chapters::from_media_info(&info);
        if !found.is_empty() {
            with_chapters += 1;
        }
        replace_candidates(db, &file_id, &key, Source::Chapter, &found).await?;
    }
    Ok(with_chapters)
}

/// Writes IntroDB candidates for every episode and movie file with an IMDb
/// id. Returns how many files got a candidate.
pub async fn import_introdb(db: &Db, index: &introdb::Index) -> Result<usize> {
    let mut matched = 0;
    let mut targets: Vec<(FileInfo, Vec<Candidate>)> = Vec::new();
    for e in episode_files(db).await? {
        let rows = index.episode(&e.key.0, e.key.1, e.key.2);
        targets.push((e.file, rows.iter().map(introdb::Row::candidate).collect()));
    }
    for m in movie_files(db).await? {
        let rows = index.movie(&m.imdb);
        targets.push((m.file, rows.iter().map(introdb::Row::candidate).collect()));
    }
    for (file, cands) in targets {
        let Some(key) = file.content_key() else {
            continue;
        };
        if !cands.is_empty() {
            matched += 1;
        }
        replace_candidates(db, &file.file_id, &key, Source::Introdb, &cands).await?;
    }
    Ok(matched)
}

/// Writes Plex candidates for every moss file a Plex file matches.
pub async fn import_plex(db: &Db, items: &[plex::Item], maps: &[PathMap]) -> Result<plex::Stats> {
    let all = files(db).await?;
    let moss: Vec<MossFile> = all
        .iter()
        .map(|f| MossFile {
            file_id: f.file_id.clone(),
            path: f.path.clone(),
            size: f.size,
            duration_ms: f.duration_ms,
        })
        .collect();
    let (matches, stats) = plex::match_files(items, &moss, maps);
    for m in matches {
        let Some(info) = all.iter().find(|f| f.file_id == m.file_id) else {
            continue;
        };
        let Some(key) = info.content_key() else {
            continue;
        };
        replace_candidates(db, &m.file_id, &key, Source::Plex, &m.candidates).await?;
    }
    Ok(stats)
}

/// Every current candidate of `source` on an episode file, keyed by episode,
/// for the harness.
pub async fn export_episode_candidates(
    db: &Db,
    source: Source,
) -> Result<Vec<(EpisodeKey, Candidate)>> {
    let mut out = Vec::new();
    for e in episode_files(db).await? {
        let Some(key) = e.file.content_key() else {
            continue;
        };
        for c in candidates(db, &e.file.file_id).await? {
            if c.content_key == key && c.candidate.source == source {
                out.push((e.key.clone(), c.candidate));
            }
        }
    }
    Ok(out)
}

/// An episode file in a regular season (not specials), with a probed duration.
#[derive(Clone, Debug, PartialEq)]
pub struct SeasonFile {
    pub file: FileInfo,
    pub library_id: String,
    pub series_id: String,
    /// When the file was first seen (ms).
    pub added_at: i64,
    pub season_id: String,
    pub episode_id: String,
    /// The episode number in its season.
    pub episode: i64,
}

impl SeasonFile {
    /// The content key; season files always have a duration.
    pub fn content_key(&self) -> String {
        self.file.content_key().unwrap_or_default()
    }
}

fn season_files_where(filter: &str) -> String {
    format!(
        "SELECT {FILE_COLUMNS}, vf.library_id, e.series_id, vf.added_at, e.season_id, \
         e.id AS episode_id, e.number AS episode \
         FROM video_files vf \
         JOIN libraries l ON l.id = vf.library_id \
         JOIN episodes e ON e.id = vf.owner_id \
         JOIN seasons s ON s.id = e.season_id \
         WHERE vf.owner_kind = 'episode' AND vf.removed_at IS NULL \
           AND vf.duration_ms IS NOT NULL AND vf.duration_ms > 0 AND s.number > 0 \
           AND {filter} \
         ORDER BY e.season_id, e.number, vf.id"
    )
}

fn season_file(r: &Row) -> Result<SeasonFile> {
    Ok(SeasonFile {
        file: file_info(r)?,
        library_id: r.get("library_id")?,
        series_id: r.get("series_id")?,
        added_at: r.get("added_at")?,
        season_id: r.get("season_id")?,
        episode_id: r.get("episode_id")?,
        episode: r.get("episode")?,
    })
}

/// The season files of a library, by season and episode number.
pub async fn library_season_files(db: &Db, library_id: &str) -> Result<Vec<SeasonFile>> {
    let rows = db
        .query(&season_files_where("vf.library_id = ?"))
        .bind(library_id)
        .fetch_all(db)
        .await?;
    rows.iter().map(season_file).collect()
}

/// The files of one season, by episode number.
pub async fn season_files(db: &Db, season_id: &str) -> Result<Vec<SeasonFile>> {
    let rows = db
        .query(&season_files_where("e.season_id = ?"))
        .bind(season_id)
        .fetch_all(db)
        .await?;
    rows.iter().map(season_file).collect()
}

/// The season files of a series, by season and episode number.
pub async fn series_season_files(db: &Db, series_id: &str) -> Result<Vec<SeasonFile>> {
    let rows = db
        .query(&season_files_where("e.series_id = ?"))
        .bind(series_id)
        .fetch_all(db)
        .await?;
    rows.iter().map(season_file).collect()
}

/// One file as a season file, when it is an episode file in a regular season
/// with a duration.
pub async fn season_file_of(db: &Db, file_id: &str) -> Result<Option<SeasonFile>> {
    let row = db
        .query(&season_files_where("vf.id = ?"))
        .bind(file_id)
        .fetch_optional(db)
        .await?;
    row.as_ref().map(season_file).transpose()
}

/// The ids and kinds of the libraries detection runs on (shows and movies).
pub async fn segment_libraries(db: &Db) -> Result<Vec<(String, String)>> {
    let rows = db
        .query("SELECT id, kind FROM libraries WHERE kind IN (?, ?) ORDER BY id")
        .bind(moss_catalog::KIND_SHOWS)
        .bind(moss_catalog::KIND_MOVIES)
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|r| Ok((r.get("id")?, r.get("kind")?)))
        .collect()
}

/// Each shows and movies library with the time its latest scan finished
/// (0: never).
pub async fn segment_library_scans(db: &Db) -> Result<std::collections::HashMap<String, i64>> {
    let rows = db
        .query("SELECT id, last_scan_at FROM libraries WHERE kind IN (?, ?)")
        .bind(moss_catalog::KIND_SHOWS)
        .bind(moss_catalog::KIND_MOVIES)
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|r| {
            Ok((
                r.get("id")?,
                r.get::<Option<i64>>("last_scan_at")?.unwrap_or(0),
            ))
        })
        .collect()
}

/// A library's kind, if it exists.
pub async fn library_kind(db: &Db, library_id: &str) -> Result<Option<String>> {
    let row = db
        .query("SELECT kind FROM libraries WHERE id = ?")
        .bind(library_id)
        .fetch_optional(db)
        .await?;
    row.map(|r| r.get("kind")).transpose()
}

/// A movie file with a probed duration.
#[derive(Clone, Debug, PartialEq)]
pub struct MovieEntry {
    pub file: FileInfo,
    pub library_id: String,
    pub movie_id: String,
    /// When the file was first seen (ms).
    pub added_at: i64,
}

impl MovieEntry {
    /// The content key; movie entries always have a duration.
    pub fn content_key(&self) -> String {
        self.file.content_key().unwrap_or_default()
    }
}

async fn movie_entries(db: &Db, filter: &str, id: &str) -> Result<Vec<MovieEntry>> {
    let rows = db
        .query(&format!(
            "SELECT {FILE_COLUMNS}, vf.library_id, vf.owner_id AS movie_id, vf.added_at \
             FROM video_files vf JOIN libraries l ON l.id = vf.library_id \
             WHERE vf.owner_kind = 'movie' AND vf.removed_at IS NULL \
               AND vf.duration_ms IS NOT NULL AND vf.duration_ms > 0 AND {filter} \
             ORDER BY vf.owner_id, vf.id"
        ))
        .bind(id)
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|r| {
            Ok(MovieEntry {
                file: file_info(r)?,
                library_id: r.get("library_id")?,
                movie_id: r.get("movie_id")?,
                added_at: r.get("added_at")?,
            })
        })
        .collect()
}

/// The movie files of a library.
pub async fn library_movie_files(db: &Db, library_id: &str) -> Result<Vec<MovieEntry>> {
    movie_entries(db, "vf.library_id = ?", library_id).await
}

/// The files of one movie.
pub async fn movie_files_of(db: &Db, movie_id: &str) -> Result<Vec<MovieEntry>> {
    movie_entries(db, "vf.owner_id = ?", movie_id).await
}

/// One file as a movie file, when it is one with a duration.
pub async fn movie_file_of(db: &Db, file_id: &str) -> Result<Option<MovieEntry>> {
    Ok(movie_entries(db, "vf.id = ?", file_id).await?.pop())
}

/// The input of a movie file's last detection, if it ran.
pub async fn file_run(db: &Db, file_id: &str) -> Result<Option<String>> {
    let row = db
        .query("SELECT input FROM segment_file_runs WHERE file_id = ?")
        .bind(file_id)
        .fetch_optional(db)
        .await?;
    row.map(|r| r.get("input")).transpose()
}

/// The last detection input of every movie file of a library, by file id.
pub async fn library_file_runs(
    db: &Db,
    library_id: &str,
) -> Result<std::collections::HashMap<String, String>> {
    let rows = db
        .query(
            "SELECT r.file_id, r.input FROM segment_file_runs r \
             JOIN video_files vf ON vf.id = r.file_id WHERE vf.library_id = ?",
        )
        .bind(library_id)
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|r| Ok((r.get("file_id")?, r.get("input")?)))
        .collect()
}

/// Records that a movie file was detected with input `input`.
pub async fn set_file_run(db: &Db, file_id: &str, input: &str) -> Result<()> {
    db.query(
        "INSERT INTO segment_file_runs (file_id, input, ran_at) VALUES (?, ?, ?) \
         ON CONFLICT (file_id) DO UPDATE SET input = excluded.input, ran_at = excluded.ran_at",
    )
    .bind(file_id)
    .bind(input)
    .bind(Timestamp::now().0)
    .execute(db)
    .await?;
    Ok(())
}

/// The input digest of a season's last comparison, if it was compared.
pub async fn season_run(db: &Db, season_id: &str) -> Result<Option<String>> {
    let row = db
        .query("SELECT input FROM segment_runs WHERE season_id = ?")
        .bind(season_id)
        .fetch_optional(db)
        .await?;
    row.map(|r| r.get("input")).transpose()
}

/// Records that a season was compared with input digest `input`.
pub async fn set_season_run(db: &Db, season_id: &str, input: &str) -> Result<()> {
    db.query(
        "INSERT INTO segment_runs (season_id, input, ran_at) VALUES (?, ?, ?) \
         ON CONFLICT (season_id) DO UPDATE SET input = excluded.input, ran_at = excluded.ran_at",
    )
    .bind(season_id)
    .bind(input)
    .bind(Timestamp::now().0)
    .execute(db)
    .await?;
    Ok(())
}

// ---- admin edits ----

/// The kinds locked for a file's content key `key`.
pub async fn locked_kinds(db: &Db, file_id: &str, key: &str) -> Result<Vec<Kind>> {
    let rows = db
        .query("SELECT kind FROM segment_locks WHERE file_id = ? AND content_key = ?")
        .bind(file_id)
        .bind(key)
        .fetch_all(db)
        .await?;
    let mut out = Vec::new();
    for r in &rows {
        let kind: String = r.get("kind")?;
        out.push(Kind::parse(&kind).ok_or_else(|| bad("kind", &kind))?);
    }
    out.sort();
    Ok(out)
}

/// One span an admin sets.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub start_ms: i64,
    /// `None` = to the end of the file.
    pub end_ms: Option<i64>,
    pub is_final: bool,
}

/// Checks admin spans against a file of `duration_ms`: each starts at 0 or
/// later and ends after its start, within the file; spans do not overlap; at
/// most one is final.
pub fn check_spans(spans: &[Span], duration_ms: i64) -> std::result::Result<(), String> {
    let mut sorted: Vec<&Span> = spans.iter().collect();
    sorted.sort_by_key(|s| s.start_ms);
    for s in &sorted {
        let end = s.end_ms.unwrap_or(duration_ms);
        if s.start_ms < 0 || end <= s.start_ms || end > duration_ms {
            return Err(format!(
                "span {}..{:?} is not inside the file (0..{duration_ms} ms)",
                s.start_ms, s.end_ms
            ));
        }
    }
    for w in sorted.windows(2) {
        if w[0].end_ms.unwrap_or(duration_ms) > w[1].start_ms {
            return Err("spans overlap".to_string());
        }
    }
    if spans.iter().filter(|s| s.is_final).count() > 1 {
        return Err("at most one span may be final".to_string());
    }
    Ok(())
}

async fn lock_row(
    db: &Db,
    tx: &mut moss_platform::db::Tx,
    file_id: &str,
    key: &str,
    kind: Kind,
    by: &str,
) -> Result<()> {
    db.query(
        "INSERT INTO segment_locks (file_id, content_key, kind, updated_by, updated_at) \
         VALUES (?, ?, ?, ?, ?) ON CONFLICT (file_id, kind) DO UPDATE SET \
         content_key = excluded.content_key, updated_by = excluded.updated_by, \
         updated_at = excluded.updated_at",
    )
    .bind(file_id)
    .bind(key)
    .bind(kind.as_str())
    .bind(by)
    .bind(Timestamp::now().0)
    .execute_tx(tx)
    .await?;
    Ok(())
}

/// Sets the segments of one kind by hand: they become `manual` candidates
/// (replacing earlier manual ones of that kind), the kind is locked, and the
/// resolved rows of that kind are replaced. An empty `spans` hides the kind.
/// Returns the file's resolved segments, or `None` when the file is gone or
/// has no duration. Check `spans` with [`check_spans`] first.
pub async fn set_manual(
    db: &Db,
    file_id: &str,
    kind: Kind,
    spans: &[Span],
    by: &str,
) -> Result<Option<Vec<Segment>>> {
    let Some(key) = file(db, file_id).await?.and_then(|f| f.content_key()) else {
        return Ok(None);
    };
    let now = Timestamp::now().0;
    let mut tx = db.begin().await?;
    db.query("DELETE FROM segment_sources WHERE file_id = ? AND source = ? AND kind = ?")
        .bind(file_id)
        .bind(Source::Manual.as_str())
        .bind(kind.as_str())
        .execute_tx(&mut tx)
        .await?;
    db.query("DELETE FROM media_segments WHERE file_id = ? AND kind = ?")
        .bind(file_id)
        .bind(kind.as_str())
        .execute_tx(&mut tx)
        .await?;
    for s in spans {
        db.query(
            "INSERT INTO segment_sources (id, file_id, content_key, source, kind, start_ms, end_ms, \
             is_final, confidence, ref_duration_ms, detail, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?)",
        )
        .bind(moss_catalog::new_id())
        .bind(file_id)
        .bind(key.as_str())
        .bind(Source::Manual.as_str())
        .bind(kind.as_str())
        .bind(s.start_ms)
        .bind(s.end_ms)
        .bind(s.is_final)
        .bind(1.0)
        .bind(serde_json::json!({ "by": by }).to_string())
        .bind(now)
        .execute_tx(&mut tx)
        .await?;
        db.query(
            "INSERT INTO media_segments (id, file_id, content_key, kind, start_ms, end_ms, is_final, \
             source, confidence, locked, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(moss_catalog::new_id())
        .bind(file_id)
        .bind(key.as_str())
        .bind(kind.as_str())
        .bind(s.start_ms)
        .bind(s.end_ms)
        .bind(s.is_final)
        .bind(Source::Manual.as_str())
        .bind(1.0)
        .bind(true)
        .bind(now)
        .execute_tx(&mut tx)
        .await?;
    }
    lock_row(db, &mut tx, file_id, &key, kind, by).await?;
    tx.commit().await?;
    resolve_file(db, file_id).await.map(Some)
}

/// Locks one kind as it is resolved now (no segment: the kind stays empty).
pub async fn lock(db: &Db, file_id: &str, kind: Kind, by: &str) -> Result<Option<Vec<Segment>>> {
    let Some(key) = file(db, file_id).await?.and_then(|f| f.content_key()) else {
        return Ok(None);
    };
    let mut tx = db.begin().await?;
    db.query(
        "UPDATE media_segments SET locked = ? WHERE file_id = ? AND kind = ? AND content_key = ?",
    )
    .bind(true)
    .bind(file_id)
    .bind(kind.as_str())
    .bind(key.as_str())
    .execute_tx(&mut tx)
    .await?;
    lock_row(db, &mut tx, file_id, &key, kind, by).await?;
    tx.commit().await?;
    resolve_file(db, file_id).await.map(Some)
}

/// Undoes admin edits of one kind: drops its manual candidates and its lock,
/// and resolves the file again from the other sources.
pub async fn unlock(db: &Db, file_id: &str, kind: Kind) -> Result<Option<Vec<Segment>>> {
    if file(db, file_id).await?.is_none() {
        return Ok(None);
    }
    let mut tx = db.begin().await?;
    db.query("DELETE FROM segment_sources WHERE file_id = ? AND source = ? AND kind = ?")
        .bind(file_id)
        .bind(Source::Manual.as_str())
        .bind(kind.as_str())
        .execute_tx(&mut tx)
        .await?;
    db.query("DELETE FROM segment_locks WHERE file_id = ? AND kind = ?")
        .bind(file_id)
        .bind(kind.as_str())
        .execute_tx(&mut tx)
        .await?;
    db.query("UPDATE media_segments SET locked = ? WHERE file_id = ? AND kind = ?")
        .bind(false)
        .bind(file_id)
        .bind(kind.as_str())
        .execute_tx(&mut tx)
        .await?;
    tx.commit().await?;
    resolve_file(db, file_id).await.map(Some)
}

/// The current resolved segments of a file (rows of its content key only).
pub async fn current_segments(db: &Db, file_id: &str) -> Result<Vec<Segment>> {
    let Some(key) = file(db, file_id).await?.and_then(|f| f.content_key()) else {
        return Ok(Vec::new());
    };
    Ok(segments(db, file_id)
        .await?
        .into_iter()
        .filter(|(k, _)| *k == key)
        .map(|(_, s)| s)
        .collect())
}

/// A segment as a player gets it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PlaybackSegment {
    pub kind: &'static str,
    pub start_ms: i64,
    /// `None` = to the end of the file.
    pub end_ms: Option<i64>,
    /// The last credits block: autoplay waits for it.
    #[serde(rename = "final")]
    pub is_final: bool,
}

/// The resolved segments of a file for `content_key`, in time order, read on
/// a held connection. Rows of another content key (the file changed since)
/// are left out.
pub async fn playback_segments_on(
    db: &mut DbRef<'_>,
    file_id: &str,
    content_key: &str,
) -> Result<Vec<PlaybackSegment>> {
    let rows = db
        .query(
            "SELECT kind, start_ms, end_ms, is_final FROM media_segments \
             WHERE file_id = ? AND content_key = ? ORDER BY start_ms, kind",
        )
        .bind(file_id)
        .bind(content_key)
        .fetch_all_on(db)
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let kind: String = r.get("kind")?;
        // A kind this build does not know is skipped, not an error.
        let Some(kind) = Kind::parse(&kind) else {
            continue;
        };
        out.push(PlaybackSegment {
            kind: kind.as_str(),
            start_ms: r.get("start_ms")?,
            end_ms: r.get("end_ms")?,
            is_final: r.get("is_final")?,
        });
    }
    Ok(out)
}
