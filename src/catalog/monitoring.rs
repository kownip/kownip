//! The monitored flags the catalog sets on its own: a new season follows its
//! series' `monitor_new_seasons`, a new episode follows its season, and an
//! open request monitors what it asks for once the rows it names exist.

use super::*;
use crate::platform::db::Tx;

/// The request states whose title should be monitored: approved and not
/// closed. `available` is in because the import that makes a request
/// available is what brings its rows, by a scan that runs after it. The
/// values are `acquisition::requests::state`.
pub const OPEN_REQUEST_STATES: &[&str] = &["wanted", "grabbed", "available"];

/// What one request asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// `movie` or `episode` (the request kinds).
    pub kind: String,
    /// The season, for episodes.
    pub season: Option<i64>,
    /// The episode numbers; empty is the whole season.
    pub episodes: Vec<i64>,
}

impl Store {
    /// Monitors what a request for `metadata_id` in `library_id` asks for,
    /// when its rows are in that library: the film, or the series, the season
    /// and the asked episodes (all of them when none is named). Only turns
    /// flags on. Returns whether a title row was found.
    pub async fn monitor_wanted(
        &self,
        metadata_id: &str,
        library_id: &str,
        wanted: &Wanted,
    ) -> Result<bool> {
        let mut tx = self.db.begin().await?;
        let found = monitor_wanted_tx(&mut tx, metadata_id, library_id, wanted).await?;
        tx.commit().await?;
        Ok(found)
    }

    /// The flag a new season gets. Specials (season 0) are never monitored
    /// on their own. Another season is monitored when its series is
    /// monitored, monitors new seasons (`monitor_new_seasons = all`) and the
    /// season is new: it has no air date or airs on or after the day the
    /// series was added. So the first guide fill of a series, which adds
    /// seasons that aired before, does not monitor them.
    pub(crate) async fn new_season_flag(&self, season: &Season) -> Result<bool> {
        if season.number == 0 {
            return Ok(false);
        }
        let row = self
            .db
            .query("SELECT monitored, monitor_new_seasons, added_at FROM series WHERE id = ?")
            .bind(season.series_id.clone())
            .fetch_optional(&self.db)
            .await?;
        let Some(row) = row else {
            return Ok(false);
        };
        let monitored: bool = row.get("monitored")?;
        let new_seasons: String = row.get("monitor_new_seasons")?;
        if !monitored || new_seasons != "all" {
            return Ok(false);
        }
        let added = Timestamp(row.get::<i64>("added_at")?).rfc3339();
        let added_day = added.get(..10).unwrap_or_default();
        Ok(season.air_date.is_empty() || season.air_date.as_str() >= added_day)
    }
}

/// The flag a new episode of `season_id` numbered `number`, airing on
/// `air_date`, gets. An open request for the series that asks for the whole
/// season or lists the episode monitors it, with the series and the season.
/// An open request that lists other episodes of the season holds back an
/// unlisted episode that aired before the series was added (the first guide
/// fill, as in [`Store::new_season_flag`]). Otherwise the episode takes its
/// season's flag, so a stale request never overrides an administrator for
/// new airings.
pub(crate) async fn new_episode_flag_tx(
    tx: &mut Tx,
    season_id: &str,
    number: i64,
    air_date: &str,
) -> Result<bool> {
    let row = tx
        .query(
            "SELECT se.monitored, se.number, s.id AS series_id, s.metadata_id, s.library_id, \
             s.added_at \
             FROM seasons se JOIN series s ON s.id = se.series_id WHERE se.id = ?",
        )
        .bind(season_id.to_string())
        .fetch_optional_tx(tx)
        .await?;
    let Some(row) = row else {
        return Ok(false);
    };
    let inherited: bool = row.get("monitored")?;
    let season_number: i64 = row.get("number")?;
    let metadata_id: Option<String> = row.get("metadata_id")?;
    let Some(metadata_id) = metadata_id.filter(|m| !m.is_empty()) else {
        return Ok(inherited);
    };
    let library_id: String = row.get("library_id")?;
    let asked: Vec<Wanted> = open_requests_tx(tx, &metadata_id, &library_id)
        .await?
        .into_iter()
        .filter(|w| w.kind != "movie" && w.season == Some(season_number))
        .collect();
    if asked.is_empty() {
        return Ok(inherited);
    }
    let on = asked
        .iter()
        .any(|w| w.episodes.is_empty() || w.episodes.contains(&number));
    if !on {
        let added = Timestamp(row.get::<i64>("added_at")?).rfc3339();
        let added_day = added.get(..10).unwrap_or_default();
        let old = !air_date.is_empty() && air_date < added_day;
        return Ok(inherited && !old);
    }
    let series_id: String = row.get("series_id")?;
    tx.query("UPDATE series SET monitored = TRUE WHERE id = ?")
        .bind(series_id)
        .execute_tx(tx)
        .await?;
    tx.query("UPDATE seasons SET monitored = TRUE WHERE id = ?")
        .bind(season_id.to_string())
        .execute_tx(tx)
        .await?;
    Ok(true)
}

/// Applies every open request for the title row `id` of `table` (`movies`
/// or `series`), once it is linked to its provider row.
pub(crate) async fn monitor_requested_tx(tx: &mut Tx, table: &str, id: &str) -> Result<()> {
    let row = tx
        .query(&format!(
            "SELECT metadata_id, library_id FROM {table} WHERE id = ?"
        ))
        .bind(id.to_string())
        .fetch_optional_tx(tx)
        .await?;
    let Some(row) = row else {
        return Ok(());
    };
    let metadata_id: Option<String> = row.get("metadata_id")?;
    let Some(metadata_id) = metadata_id.filter(|m| !m.is_empty()) else {
        return Ok(());
    };
    let library_id: String = row.get("library_id")?;
    let movie = table == "movies";
    for wanted in open_requests_tx(tx, &metadata_id, &library_id).await? {
        if (wanted.kind == "movie") == movie {
            monitor_wanted_tx(tx, &metadata_id, &library_id, &wanted).await?;
        }
    }
    Ok(())
}

/// The open requests for `metadata_id` in `library_id`.
async fn open_requests_tx(tx: &mut Tx, metadata_id: &str, library_id: &str) -> Result<Vec<Wanted>> {
    let states = vec!["?"; OPEN_REQUEST_STATES.len()].join(", ");
    let mut query = tx
        .query(&format!(
            "SELECT kind, season, episodes FROM requests \
             WHERE metadata_id = ? AND library_id = ? AND state IN ({states})"
        ))
        .bind(metadata_id.to_string())
        .bind(library_id.to_string());
    for state in OPEN_REQUEST_STATES {
        query = query.bind(*state);
    }
    let rows = query.fetch_all_tx(tx).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let episodes: Option<String> = row.get("episodes")?;
        out.push(Wanted {
            kind: row.get("kind")?,
            season: row.get("season")?,
            episodes: episodes
                .filter(|e| !e.is_empty())
                .and_then(|e| serde_json::from_str(&e).ok())
                .unwrap_or_default(),
        });
    }
    Ok(out)
}

async fn monitor_wanted_tx(
    tx: &mut Tx,
    metadata_id: &str,
    library_id: &str,
    wanted: &Wanted,
) -> Result<bool> {
    if wanted.kind == "movie" {
        let n = tx
            .query("UPDATE movies SET monitored = TRUE WHERE metadata_id = ? AND library_id = ?")
            .bind(metadata_id.to_string())
            .bind(library_id.to_string())
            .execute_tx(tx)
            .await?;
        return Ok(n > 0);
    }
    let rows = tx
        .query("SELECT id FROM series WHERE metadata_id = ? AND library_id = ?")
        .bind(metadata_id.to_string())
        .bind(library_id.to_string())
        .fetch_all_tx(tx)
        .await?;
    let Some(season) = wanted.season else {
        return Ok(false);
    };
    for row in &rows {
        let series_id: String = row.get("id")?;
        tx.query("UPDATE series SET monitored = TRUE WHERE id = ?")
            .bind(series_id.clone())
            .execute_tx(tx)
            .await?;
        tx.query("UPDATE seasons SET monitored = TRUE WHERE series_id = ? AND number = ?")
            .bind(series_id.clone())
            .bind(season)
            .execute_tx(tx)
            .await?;
        let numbers = if wanted.episodes.is_empty() {
            String::new()
        } else {
            format!(
                " AND number IN ({})",
                vec!["?"; wanted.episodes.len()].join(", ")
            )
        };
        let mut query = tx
            .query(&format!(
                "UPDATE episodes SET monitored = TRUE WHERE season_id IN \
                 (SELECT id FROM seasons WHERE series_id = ? AND number = ?){numbers}"
            ))
            .bind(series_id)
            .bind(season);
        for n in &wanted.episodes {
            query = query.bind(*n);
        }
        query.execute_tx(tx).await?;
    }
    Ok(!rows.is_empty())
}
