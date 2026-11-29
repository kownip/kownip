//! Episode rows for the episodes a provider guide lists, with or without a
//! file, and the cleanup when the guide or a setting drops them.

use std::collections::BTreeSet;

use super::*;
use crate::platform::db;

/// An episode row the guide lists.
#[derive(Debug, Clone)]
pub struct GuideEpisodeRow {
    /// The stored row.
    pub episode: Episode,
    /// The guide season the episode is listed in.
    pub season_number: i64,
    /// The row was created by this call.
    pub created: bool,
}

/// Where a series' numbered episodes (season above 0) go when its episode
/// order or its guide changes. Every list holds the same episodes in the
/// same order: entry `i` is the episode with absolute number `i + 1`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Regroup {
    /// The place (season, number) of each episode in the new guide.
    pub target: Vec<(i64, i64)>,
    /// The guides the stored rows may follow, the new one included, most
    /// likely first (a tie in matched rows goes to the earlier one).
    pub sources: Vec<Vec<(i64, i64)>>,
    /// The place of each episode in the other episode order.
    pub alternate: Vec<(i64, i64)>,
}

/// One episode row a regroup placed, or left where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeMove {
    /// The episode id.
    pub id: String,
    /// Its season and number before.
    pub from: (i64, i64),
    /// Its season and number after.
    pub to: (i64, i64),
}

/// Work that names episodes by season and number (open requests, grab
/// targets) and follows the rows when a regroup moves them, in the
/// regroup's own transaction.
#[async_trait]
pub trait RegroupHook: Send + Sync {
    /// The rows of library series `series_id` moved (`moves` lists every
    /// numbered row, moved or not). The rows are in their new places in `tx`.
    async fn regrouped(
        &self,
        tx: &mut db::Tx,
        series_id: &str,
        moves: &[EpisodeMove],
    ) -> std::result::Result<(), db::Error>;
}

/// What [`Store::regroup_episodes`] did.
#[derive(Debug, Clone, Default)]
pub struct Regrouped {
    /// Every numbered, non-manual row, moved or not.
    pub moves: Vec<EpisodeMove>,
    /// The image files of the seasons the regroup emptied and deleted.
    pub removed_paths: Vec<String>,
}

impl Regrouped {
    /// Whether a row changed season or number.
    pub fn moved(&self) -> bool {
        self.moves.iter().any(|m| m.from != m.to)
    }
}

/// The item a file's episode marker (`at`, season and number) names: the
/// one at that place, else the one whose place in the series' other
/// episode order it is (a file named in the order the series does not
/// use). Import (a grab's wanted episodes) and the scanner (a series'
/// rows) both resolve a marker this way.
pub fn at_place<T>(
    items: &[T],
    at: (i64, i64),
    place: impl Fn(&T) -> (i64, i64),
    alternate: impl Fn(&T) -> Option<(i64, i64)>,
) -> Option<&T> {
    items
        .iter()
        .find(|i| place(i) == at)
        .or_else(|| items.iter().find(|i| alternate(i) == Some(at)))
}

/// One episode row's places, for [`at_place`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodePlace {
    /// The episode id.
    pub id: String,
    /// Its season and number.
    pub place: (i64, i64),
    /// Its season and number in the other episode order.
    pub alternate: Option<(i64, i64)>,
}

/// One stored row as the regroup sees it.
struct RegroupRow {
    id: String,
    season_id: String,
    season: i64,
    number: i64,
    season_monitored: bool,
    filed: bool,
    absolute: Option<i64>,
    alternate: (Option<i64>, Option<i64>),
}

impl Store {
    /// Moves the series' numbered episode rows to their place in
    /// `plan.target`, in one transaction. A row is found by its season and
    /// number in the source guide that places the most rows (else in the
    /// other sources), which gives its absolute number and so its new place.
    /// The row keeps its id, so its files, watch state, flags and links
    /// stay. Every placed row gets its absolute number and its place in the
    /// other order. Specials, manual rows and rows no source places stay as
    /// they are (the guide cleanup handles the last). When two rows claim
    /// one episode, the one with a file wins (then the one the main source
    /// places); the other takes the first free episode another source gives
    /// it. With none it is a copy: it becomes unmatched with no absolute
    /// number, and moves past the end of its season when its place is taken
    /// or is the new guide's place of another episode. A season the moves
    /// need is created (monitored when a moved row's season was); a season
    /// they empty is deleted with its refs. When a row moved, `hook` follows
    /// the moves in the same transaction.
    pub async fn regroup_episodes(
        &self,
        series_id: &str,
        plan: &Regroup,
        hook: Option<&dyn RegroupHook>,
    ) -> Result<Regrouped> {
        use std::collections::{BTreeMap, HashMap};
        let mut tx = self.db.begin().await?;
        let found = tx
            .query(&self.q(
                "SELECT e.id, e.season_id, e.number, e.match_status, e.absolute_number, \
                 e.alt_season, e.alt_number, se.number AS season_number, \
                 se.monitored AS season_monitored, \
                 EXISTS (SELECT 1 FROM video_files f WHERE f.owner_kind = ? AND f.owner_id = e.id) \
                 AS filed \
                 FROM episodes e JOIN seasons se ON se.id = e.season_id WHERE e.series_id = ? \
                 ORDER BY se.number, e.number",
            ))
            .bind(OWNER_EPISODE)
            .bind(series_id.to_string())
            .fetch_all_tx(&mut tx)
            .await?;
        let mut seasons: BTreeMap<i64, String> = BTreeMap::new();
        let mut rows: Vec<RegroupRow> = Vec::new();
        // Every row's place, specials and manual rows too: a move must not
        // land on one.
        let mut held: HashMap<(i64, i64), usize> = HashMap::new();
        for row in &found {
            let season: i64 = row.get("season_number")?;
            let season_id: String = row.get("season_id")?;
            seasons.insert(season, season_id.clone());
            let number: i64 = row.get("number")?;
            let status: String = row.get("match_status")?;
            if season <= 0 || status == MATCH_MANUAL {
                held.insert((season, number), usize::MAX);
                continue;
            }
            rows.push(RegroupRow {
                id: row.get("id")?,
                season_id,
                season,
                number,
                season_monitored: row.get("season_monitored")?,
                filed: row.get("filed")?,
                absolute: row.get("absolute_number")?,
                alternate: (row.get("alt_season")?, row.get("alt_number")?),
            });
        }
        let index: Vec<HashMap<(i64, i64), usize>> = plan
            .sources
            .iter()
            .map(|s| s.iter().enumerate().map(|(i, p)| (*p, i)).collect())
            .collect();
        let main = (0..index.len())
            .max_by_key(|i| {
                let hits = rows
                    .iter()
                    .filter(|r| index[*i].contains_key(&(r.season, r.number)))
                    .count();
                (hits, std::cmp::Reverse(*i))
            })
            .unwrap_or(0);
        // Each row's episodes (its index in the lists) by source, the main
        // source first, each once, with whether the main source gave it.
        let candidates = |r: &RegroupRow| -> Vec<(usize, bool)> {
            let key = (r.season, r.number);
            let mut out: Vec<(usize, bool)> = Vec::new();
            let order = std::iter::once(main).chain((0..index.len()).filter(|i| *i != main));
            for s in order {
                if let Some(i) = index.get(s).and_then(|m| m.get(&key)) {
                    if *i < plan.target.len() && !out.iter().any(|(j, _)| j == i) {
                        out.push((*i, s == main));
                    }
                }
            }
            out
        };
        let wanted: Vec<Vec<(usize, bool)>> = rows.iter().map(candidates).collect();
        // Claims: a row with a file first, then one the main source places,
        // then one already in its place.
        let mut order: Vec<usize> = (0..rows.len()).filter(|k| !wanted[*k].is_empty()).collect();
        order.sort_by_key(|k| {
            let r = &rows[*k];
            let (i, by_main) = wanted[*k][0];
            (
                !r.filed,
                !by_main,
                plan.target[i] != (r.season, r.number),
                *k,
            )
        });
        let mut episode_of: Vec<Option<usize>> = vec![None; rows.len()];
        let mut claimed: std::collections::HashSet<usize> = Default::default();
        // Each row's first episode first; then a row that lost it takes the
        // first free one another source gives it.
        for k in &order {
            let i = wanted[*k][0].0;
            if claimed.insert(i) {
                episode_of[*k] = Some(i);
            }
        }
        for k in &order {
            if episode_of[*k].is_some() {
                continue;
            }
            if let Some((i, _)) = wanted[*k]
                .iter()
                .skip(1)
                .find(|(i, _)| !claimed.contains(i))
            {
                claimed.insert(*i);
                episode_of[*k] = Some(*i);
            }
        }
        let mut to: Vec<(i64, i64)> = rows.iter().map(|r| (r.season, r.number)).collect();
        for (k, i) in episode_of.iter().enumerate() {
            if let Some(i) = i {
                to[k] = plan.target[*i];
            }
        }
        // A row that lost its every episode to another row is a copy: it
        // becomes unmatched and moves past the end of its season when its
        // place is taken or is the new guide's place of another episode
        // (it is not that episode). A row no source places keeps its place
        // unless a placed row took it.
        let mut taken: HashMap<(i64, i64), usize> = held.clone();
        for (k, i) in episode_of.iter().enumerate() {
            if i.is_some() {
                taken.insert(to[k], k);
            }
        }
        let planned: std::collections::HashSet<(i64, i64)> = plan.target.iter().copied().collect();
        let mut unmatched: Vec<usize> = Vec::new();
        for k in 0..rows.len() {
            if episode_of[k].is_some() {
                continue;
            }
            let lost = !wanted[k].is_empty();
            if taken.contains_key(&to[k]) || (lost && planned.contains(&to[k])) {
                let season = to[k].0;
                let last = taken
                    .keys()
                    .chain(planned.iter())
                    .filter(|(s, _)| *s == season)
                    .map(|(_, n)| *n)
                    .max()
                    .unwrap_or(0);
                to[k] = (season, last + 1);
                unmatched.push(k);
            } else if lost {
                unmatched.push(k);
            }
            taken.insert(to[k], k);
        }
        // The seasons the moves need.
        let now = self.now();
        let mut emptied: BTreeSet<String> = BTreeSet::new();
        for k in 0..rows.len() {
            let season = to[k].0;
            if seasons.contains_key(&season) {
                continue;
            }
            let monitored = (0..rows.len()).any(|j| to[j].0 == season && rows[j].season_monitored);
            let id = new_id();
            tx.query(&self.q(
                "INSERT INTO seasons (id, series_id, number, added_at, updated_at, monitored) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            ))
            .bind(id.clone())
            .bind(series_id.to_string())
            .bind(season)
            .bind(now)
            .bind(now)
            .bind(monitored)
            .execute_tx(&mut tx)
            .await?;
            seasons.insert(season, id);
        }
        // Two passes, as (season_id, number) is unique: first out of the
        // way (negative numbers), then into place.
        let moving: Vec<usize> = (0..rows.len())
            .filter(|k| to[*k] != (rows[*k].season, rows[*k].number))
            .collect();
        for (n, k) in moving.iter().enumerate() {
            tx.query(&self.q("UPDATE episodes SET number = ? WHERE id = ?"))
                .bind(-(n as i64) - 1)
                .bind(rows[*k].id.clone())
                .execute_tx(&mut tx)
                .await?;
        }
        for k in &moving {
            let r = &rows[*k];
            let season_id = seasons[&to[*k].0].clone();
            if season_id != r.season_id {
                emptied.insert(r.season_id.clone());
            }
            tx.query(
                &self.q(
                    "UPDATE episodes SET season_id = ?, number = ?, updated_at = ? WHERE id = ?",
                ),
            )
            .bind(season_id)
            .bind(to[*k].1)
            .bind(now)
            .bind(r.id.clone())
            .execute_tx(&mut tx)
            .await?;
        }
        for (k, r) in rows.iter().enumerate() {
            let (absolute, alternate) = match episode_of[k] {
                Some(i) => (
                    Some(i as i64 + 1),
                    plan.alternate
                        .get(i)
                        .map_or((None, None), |(s, n)| (Some(*s), Some(*n))),
                ),
                None => (None, (None, None)),
            };
            // A row no guide places keeps the absolute number it had; a copy
            // loses the number of the episode another row holds.
            let absolute = if episode_of[k].is_some() || unmatched.contains(&k) {
                absolute
            } else {
                r.absolute
            };
            if absolute == r.absolute && alternate == r.alternate && !unmatched.contains(&k) {
                continue;
            }
            let status = if unmatched.contains(&k) {
                MATCH_UNMATCHED
            } else {
                "keep"
            };
            tx.query(&self.q(
                "UPDATE episodes SET absolute_number = ?, alt_season = ?, alt_number = ?, \
                 match_status = CASE WHEN ? = 'keep' THEN match_status ELSE ? END, \
                 updated_at = ? WHERE id = ?",
            ))
            .bind(absolute)
            .bind(alternate.0)
            .bind(alternate.1)
            .bind(status)
            .bind(status)
            .bind(now)
            .bind(r.id.clone())
            .execute_tx(&mut tx)
            .await?;
        }
        let removed_paths = self
            .delete_episode_rows(&mut tx, series_id, &[], &emptied)
            .await?;
        let mut done = Regrouped {
            moves: rows
                .iter()
                .enumerate()
                .map(|(k, r)| EpisodeMove {
                    id: r.id.clone(),
                    from: (r.season, r.number),
                    to: to[k],
                })
                .collect(),
            removed_paths: Vec::new(),
        };
        if let (Some(hook), true) = (hook, done.moved()) {
            hook.regrouped(&mut tx, series_id, &done.moves).await?;
        }
        tx.commit().await?;
        done.removed_paths = removed_paths;
        Ok(done)
    }

    /// The places of every episode row of the series.
    pub async fn episode_places(&self, series_id: &str) -> Result<Vec<EpisodePlace>> {
        let rows = self
            .db
            .query(&self.q(
                "SELECT e.id, e.number, e.alt_season, e.alt_number, se.number AS season_number \
                 FROM episodes e JOIN seasons se ON se.id = e.season_id WHERE e.series_id = ? \
                 ORDER BY se.number, e.number",
            ))
            .bind(series_id.to_string())
            .fetch_all(&self.db)
            .await?;
        rows.iter()
            .map(|row| {
                let alt_season: Option<i64> = row.get("alt_season")?;
                let alt_number: Option<i64> = row.get("alt_number")?;
                Ok(EpisodePlace {
                    id: row.get("id")?,
                    place: (row.get("season_number")?, row.get("number")?),
                    alternate: alt_season.zip(alt_number),
                })
            })
            .collect()
    }

    /// The series' episode order (`seasons` or `absolute`).
    pub async fn episode_order(&self, series_id: &str) -> Result<String> {
        let row = self
            .db
            .query(&self.q("SELECT episode_order FROM series WHERE id = ?"))
            .bind(series_id.to_string())
            .fetch_optional(&self.db)
            .await?
            .ok_or(Error::NotFound)?;
        Ok(row.get("episode_order")?)
    }

    /// Finds the season and episode rows for every episode in `seasons`. When
    /// `create` is set, a missing season or episode row is created as matched,
    /// with the guide's details and no file. A guide season with no episodes
    /// gets no row. Returns each guide episode that has a row, in guide order.
    pub async fn ensure_guide_episodes(
        &self,
        series_id: &str,
        seasons: &[GuideSeason],
        create: bool,
    ) -> Result<Vec<GuideEpisodeRow>> {
        let mut out = Vec::new();
        for guide in seasons.iter().filter(|s| !s.episodes.is_empty()) {
            let season = match self.find_season(series_id, guide.number).await {
                Ok(season) => season,
                Err(Error::NotFound) if create => {
                    let mut season = Season {
                        series_id: series_id.to_string(),
                        number: guide.number,
                        title: guide.title.clone(),
                        overview: guide.overview.clone(),
                        air_date: guide.air_date.clone(),
                        ..Season::default()
                    };
                    self.create_season(&mut season).await?;
                    season
                }
                Err(Error::NotFound) => continue,
                Err(e) => return Err(e),
            };
            for listed in &guide.episodes {
                let (episode, created) = match self.find_episode(&season.id, listed.number).await {
                    Ok(episode) => (episode, false),
                    Err(Error::NotFound) if create => {
                        let mut episode = Episode {
                            season_id: season.id.clone(),
                            series_id: series_id.to_string(),
                            number: listed.number,
                            absolute_number: listed.absolute_number,
                            title: listed.title.clone(),
                            overview: listed.overview.clone(),
                            air_date: listed.air_date.clone(),
                            runtime_s: listed.runtime_s,
                            match_status: MATCH_MATCHED.to_string(),
                            ..Episode::default()
                        };
                        self.save_episode(&mut episode).await?;
                        (episode, true)
                    }
                    Err(Error::NotFound) => continue,
                    Err(e) => return Err(e),
                };
                out.push(GuideEpisodeRow {
                    episode,
                    season_number: guide.number,
                    created,
                });
            }
        }
        Ok(out)
    }

    /// Handles the series' episodes that `seasons` does not list (matched by
    /// season and episode number). One with no file row is deleted with its
    /// credits, external ids, images, watch progress and title link; one with
    /// a file row is kept and set to unmatched. Manual episodes stay. Seasons
    /// this empties are deleted. An empty guide changes nothing. Returns the
    /// image files of the deleted rows, for the caller to remove.
    pub async fn drop_unlisted_episodes(
        &self,
        series_id: &str,
        seasons: &[GuideSeason],
    ) -> Result<Vec<String>> {
        let listed: BTreeSet<(i64, i64)> = seasons
            .iter()
            .flat_map(|s| s.episodes.iter().map(|e| (s.number, e.number)))
            .collect();
        if listed.is_empty() {
            return Ok(Vec::new());
        }
        let mut tx = self.db.begin().await?;
        let rows = tx
            .query(&self.q(
                "SELECT e.id, e.season_id, e.number, e.match_status, se.number AS season_number, \
                 EXISTS (SELECT 1 FROM video_files f WHERE f.owner_kind = ? AND f.owner_id = e.id) \
                 AS filed \
                 FROM episodes e JOIN seasons se ON se.id = e.season_id WHERE e.series_id = ?",
            ))
            .bind(OWNER_EPISODE)
            .bind(series_id.to_string())
            .fetch_all_tx(&mut tx)
            .await?;
        let mut gone = Vec::new();
        let mut seasons_hit = BTreeSet::new();
        for row in &rows {
            let key: (i64, i64) = (row.get("season_number")?, row.get("number")?);
            let status: String = row.get("match_status")?;
            if listed.contains(&key) || status == MATCH_MANUAL {
                continue;
            }
            let id: String = row.get("id")?;
            let filed: bool = row.get("filed")?;
            if filed {
                if status != MATCH_UNMATCHED {
                    tx.query(
                        &self
                            .q("UPDATE episodes SET match_status = ?, updated_at = ? WHERE id = ?"),
                    )
                    .bind(MATCH_UNMATCHED)
                    .bind(self.now())
                    .bind(id)
                    .execute_tx(&mut tx)
                    .await?;
                }
                continue;
            }
            seasons_hit.insert(row.get::<String>("season_id")?);
            gone.push(id);
        }
        let paths = self
            .delete_episode_rows(&mut tx, series_id, &gone, &seasons_hit)
            .await?;
        tx.commit().await?;
        Ok(paths)
    }

    /// Deletes every episode of a matched series that has no file row, with
    /// its details, images and credits, and then the seasons this empties.
    /// Manual episodes stay. Returns the image files of the deleted rows.
    pub async fn delete_episodes_without_files(&self) -> Result<Vec<String>> {
        let series = self
            .db
            .query(&self.q("SELECT id FROM series WHERE match_status = ?"))
            .bind(MATCH_MATCHED)
            .fetch_all(&self.db)
            .await?;
        let mut paths = Vec::new();
        for row in &series {
            let series_id: String = row.get("id")?;
            let mut tx = self.db.begin().await?;
            let rows = tx
                .query(&self.q(
                    "SELECT e.id, e.season_id FROM episodes e WHERE e.series_id = ? \
                     AND e.match_status <> ? AND NOT EXISTS ( \
                     SELECT 1 FROM video_files f WHERE f.owner_kind = ? AND f.owner_id = e.id)",
                ))
                .bind(series_id.clone())
                .bind(MATCH_MANUAL)
                .bind(OWNER_EPISODE)
                .fetch_all_tx(&mut tx)
                .await?;
            let mut gone = Vec::new();
            let mut seasons_hit = BTreeSet::new();
            for row in &rows {
                gone.push(row.get::<String>("id")?);
                seasons_hit.insert(row.get::<String>("season_id")?);
            }
            paths.extend(
                self.delete_episode_rows(&mut tx, &series_id, &gone, &seasons_hit)
                    .await?,
            );
            tx.commit().await?;
        }
        Ok(paths)
    }

    /// Deletes the `metadata` images of the guide rows under a library
    /// series' title row, rows and all. A library series keeps its stills on
    /// its episode rows. Returns the image files, for the caller to remove.
    pub async fn delete_guide_images(&self, series_id: &str) -> Result<Vec<String>> {
        let mut tx = self.db.begin().await?;
        let owners = "owner_kind = ? AND owner_id IN (SELECT g.id FROM titles_metadata g \
             JOIN series s ON s.metadata_id = g.parent_id \
             WHERE s.id = ? AND g.provider LIKE '%:guide')";
        let rows = tx
            .query(&self.q(&format!("SELECT file_path FROM images WHERE {owners}")))
            .bind(OWNER_METADATA)
            .bind(series_id.to_string())
            .fetch_all_tx(&mut tx)
            .await?;
        let mut paths = Vec::new();
        for row in &rows {
            paths.push(row.get::<String>("file_path")?);
        }
        if !paths.is_empty() {
            tx.query(&self.q(&format!("DELETE FROM images WHERE {owners}")))
                .bind(OWNER_METADATA)
                .bind(series_id.to_string())
                .execute_tx(&mut tx)
                .await?;
        }
        tx.commit().await?;
        Ok(paths)
    }

    /// Deletes the episodes `ids` and what hangs on them, then the seasons in
    /// `seasons` that have no episode left (with their own refs). Returns the
    /// image files of every deleted row.
    async fn delete_episode_rows(
        &self,
        tx: &mut db::Tx,
        series_id: &str,
        ids: &[String],
        seasons: &BTreeSet<String>,
    ) -> Result<Vec<String>> {
        let mut paths = Vec::new();
        for id in ids {
            for table in ["credits", "external_ids", "watch_progress"] {
                tx.query(&self.q(&format!(
                    "DELETE FROM {table} WHERE owner_kind = ? AND owner_id = ?"
                )))
                .bind(OWNER_EPISODE)
                .bind(id.clone())
                .execute_tx(tx)
                .await?;
            }
            self.delete_owner_images(tx, OWNER_EPISODE, id, &mut paths)
                .await?;
            let link = tx
                .query(&self.q("SELECT metadata_id FROM episodes WHERE id = ?"))
                .bind(id.clone())
                .fetch_optional_tx(tx)
                .await?
                .map(|r| r.get::<Option<String>>("metadata_id"))
                .transpose()?
                .flatten();
            tx.query(&self.q("DELETE FROM episodes WHERE id = ?"))
                .bind(id.clone())
                .execute_tx(tx)
                .await?;
            if let Some(link) = link {
                tx.query(&self.q(
                    "DELETE FROM titles_metadata WHERE id = ? AND provider NOT LIKE '%:guide' \
                     AND NOT EXISTS (SELECT 1 FROM episodes WHERE metadata_id = ?)",
                ))
                .bind(link.clone())
                .bind(link)
                .execute_tx(tx)
                .await?;
            }
        }
        for season in seasons {
            let empty: i64 = tx
                .query(&self.q("SELECT COUNT(*) AS n FROM episodes WHERE season_id = ?"))
                .bind(season.clone())
                .fetch_one_tx(tx)
                .await?
                .get("n")?;
            if empty > 0 {
                continue;
            }
            for table in ["credits", "external_ids"] {
                tx.query(&self.q(&format!(
                    "DELETE FROM {table} WHERE owner_kind = ? AND owner_id = ?"
                )))
                .bind(OWNER_SEASON)
                .bind(season.clone())
                .execute_tx(tx)
                .await?;
            }
            self.delete_owner_images(tx, OWNER_SEASON, season, &mut paths)
                .await?;
            tx.query(&self.q("DELETE FROM seasons WHERE id = ?"))
                .bind(season.clone())
                .execute_tx(tx)
                .await?;
        }
        if !ids.is_empty() {
            if let Some(index) = &self.index {
                let library = tx
                    .query(&self.q("SELECT library_id FROM series WHERE id = ?"))
                    .bind(series_id.to_string())
                    .fetch_optional_tx(tx)
                    .await?;
                if let Some(library) = library {
                    index
                        .prune_library(tx, &library.get::<String>("library_id")?)
                        .await?;
                }
            }
        }
        Ok(paths)
    }

    /// Deletes one owner's image rows and adds their file paths to `paths`.
    pub(super) async fn delete_owner_images(
        &self,
        tx: &mut db::Tx,
        kind: &str,
        id: &str,
        paths: &mut Vec<String>,
    ) -> Result<()> {
        let rows = tx
            .query(&self.q("SELECT file_path FROM images WHERE owner_kind = ? AND owner_id = ?"))
            .bind(kind)
            .bind(id.to_string())
            .fetch_all_tx(tx)
            .await?;
        for row in &rows {
            let path: String = row.get("file_path")?;
            if !path.is_empty() {
                paths.push(path);
            }
        }
        tx.query(&self.q("DELETE FROM images WHERE owner_kind = ? AND owner_id = ?"))
            .bind(kind)
            .bind(id.to_string())
            .execute_tx(tx)
            .await?;
        Ok(())
    }
}
