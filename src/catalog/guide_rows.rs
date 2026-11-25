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

impl Store {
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
