//! Grab targets follow a series' episode rows when a regroup (a switch of
//! the episode order, a new guide) moves them: a target names episodes by
//! season and number, and import, coverage and Wanted read those.

use std::collections::{BTreeSet, HashMap};

use super::import::{Target, TargetEpisode};
use crate::catalog::EpisodeMove;
use crate::platform::db;

/// One episode row of the series, in its new place.
#[derive(Debug, Clone, Default)]
pub(super) struct Row {
    pub title: String,
    pub absolute: Option<i64>,
    /// Its place in the other episode order.
    pub alt: Option<(i64, i64)>,
}

/// Moves the targets of every grab for library series `series_id` (any
/// state: open grabs import by them, imported ones count as coverage) to
/// the places their episodes have after `moves`, in `tx`.
pub(super) async fn remap_grabs(
    tx: &mut db::Tx,
    series_id: &str,
    moves: &[EpisodeMove],
) -> Result<(), db::Error> {
    let Some(series) = tx
        .query("SELECT library_id, metadata_id FROM series WHERE id = ?")
        .bind(series_id)
        .fetch_optional_tx(tx)
        .await?
    else {
        return Ok(());
    };
    let library_id: String = series.get("library_id")?;
    let metadata_id: Option<String> = series.get("metadata_id")?;
    let metadata_id = metadata_id.unwrap_or_default();
    // The series' provider ids, as a grab target names them.
    let mut ids: HashMap<String, String> = HashMap::new();
    for row in tx
        .query("SELECT provider, provider_id FROM titles_metadata WHERE id = ?")
        .bind(metadata_id.as_str())
        .fetch_all_tx(tx)
        .await?
    {
        ids.insert(row.get("provider")?, row.get("provider_id")?);
    }
    for row in tx
        .query("SELECT provider, external_id FROM external_ids WHERE owner_id IN (?, ?)")
        .bind(metadata_id.as_str())
        .bind(series_id)
        .fetch_all_tx(tx)
        .await?
    {
        let provider: String = row.get("provider")?;
        let value: String = row.get("external_id")?;
        ids.entry(provider).or_insert(value);
    }
    let tmdb: Option<u32> = ids.get("tmdb").and_then(|v| v.parse().ok());
    let tvdb: Option<u32> = ids.get("tvdb").and_then(|v| v.parse().ok());
    let imdb: Option<&String> = ids.get("imdb").filter(|v| !v.is_empty());
    let mut rows: HashMap<String, Row> = HashMap::new();
    for row in tx
        .query(
            "SELECT id, title, absolute_number, alt_season, alt_number FROM episodes \
             WHERE series_id = ?",
        )
        .bind(series_id)
        .fetch_all_tx(tx)
        .await?
    {
        let alt_season: Option<i64> = row.get("alt_season")?;
        let alt_number: Option<i64> = row.get("alt_number")?;
        rows.insert(
            row.get("id")?,
            Row {
                title: row.get("title")?,
                absolute: row.get("absolute_number")?,
                alt: alt_season.zip(alt_number),
            },
        );
    }
    let grabs = tx
        .query("SELECT id, target FROM grabs WHERE target IS NOT NULL")
        .fetch_all_tx(tx)
        .await?;
    for grab in grabs {
        let id: String = grab.get("id")?;
        let text: String = grab.get("target")?;
        let Ok(mut target) = serde_json::from_str::<Target>(&text) else {
            continue;
        };
        let Target::Episode {
            library_id: lib,
            tmdb_id,
            tvdb_id,
            imdb_id,
            season,
            episodes,
            title_id,
            ..
        } = &mut target
        else {
            continue;
        };
        // A target that names its series row is that row's; else (or when
        // the row is gone) the ids say whose it is, as the import does.
        let ours = match title_id.as_deref() {
            Some(id) if id == series_id => true,
            Some(id) if series_exists(tx, id).await? => false,
            _ => {
                let same = |a: Option<u32>, b: &Option<u32>| a.is_some() && a == *b;
                *lib == library_id
                    && (same(tmdb, tmdb_id)
                        || same(tvdb, tvdb_id)
                        || matches!((imdb, imdb_id.as_ref()), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b)))
            }
        };
        if !ours {
            continue;
        }
        let Some((new_season, new_episodes)) = remap_target(*season, episodes, moves, &rows) else {
            continue;
        };
        *season = new_season;
        *episodes = new_episodes;
        let json = serde_json::to_string(&target).expect("a target is JSON");
        tx.query("UPDATE grabs SET target = ? WHERE id = ?")
            .bind(json)
            .bind(id.as_str())
            .execute_tx(tx)
            .await?;
        tx.announce(crate::platform::changes::Change::grab(id.as_str()));
    }
    Ok(())
}

/// Whether series row `id` exists.
async fn series_exists(tx: &mut db::Tx, id: &str) -> Result<bool, db::Error> {
    Ok(tx
        .query("SELECT id FROM series WHERE id = ?")
        .bind(id)
        .fetch_optional_tx(tx)
        .await?
        .is_some())
}

/// An episode of a target in its new place: (place, the listed episode,
/// the row id).
type Placed<'a> = ((i64, i64), Option<&'a TargetEpisode>, Option<&'a str>);

/// Where a target's episodes (`season`, and `episodes`, none for the whole
/// season) are after `moves`; `None` when nothing changed. A whole season
/// stays whole when its rows alone fill one season; else it becomes the
/// list of its rows. The target's season is the lowest new season; an
/// episode in another one names its season. Each moved episode takes its
/// row's absolute number and its place in the other order; an episode no
/// row moved for keeps its place.
pub(super) fn remap_target(
    season: u32,
    episodes: &[TargetEpisode],
    moves: &[EpisodeMove],
    rows: &HashMap<String, Row>,
) -> Option<(u32, Vec<TargetEpisode>)> {
    let old_season = i64::from(season);
    let mut placed: Vec<Placed> = Vec::new();
    if episodes.is_empty() {
        let mut from: Vec<&EpisodeMove> = moves.iter().filter(|m| m.from.0 == old_season).collect();
        let to: BTreeSet<i64> = from.iter().map(|m| m.to.0).collect();
        if let (1, Some(new)) = (to.len(), to.first()) {
            let size = moves.iter().filter(|m| m.to.0 == *new).count();
            if size == from.len() {
                let new = u32::try_from(*new).ok()?;
                return (new != season).then(|| (new, Vec::new()));
            }
        }
        if from.is_empty() {
            return None;
        }
        from.sort_by_key(|m| m.to);
        placed = from
            .into_iter()
            .map(|m| (m.to, None, Some(m.id.as_str())))
            .collect();
    } else {
        let by_from: HashMap<(i64, i64), &EpisodeMove> =
            moves.iter().map(|m| (m.from, m)).collect();
        for e in episodes {
            let place = (i64::from(e.season.unwrap_or(season)), i64::from(e.number));
            placed.push(match by_from.get(&place) {
                Some(m) => (m.to, Some(e), Some(m.id.as_str())),
                None => (place, Some(e), None),
            });
        }
    }
    let new_season = u32::try_from(placed.iter().map(|p| p.0 .0).min()?).ok()?;
    let out: Vec<TargetEpisode> = placed
        .into_iter()
        .filter_map(|((s, n), e, id)| {
            let (s, number) = (u32::try_from(s).ok()?, u32::try_from(n).ok()?);
            let row = id.and_then(|id| rows.get(id));
            let pair = |(s, n): (i64, i64)| Some([u32::try_from(s).ok()?, u32::try_from(n).ok()?]);
            Some(TargetEpisode {
                number,
                season: (s != new_season).then_some(s),
                title: e
                    .map(|e| e.title.clone())
                    .filter(|t| !t.is_empty())
                    .or_else(|| row.map(|r| r.title.clone()))
                    .unwrap_or_default(),
                absolute: match row {
                    Some(r) => r.absolute.and_then(|a| u32::try_from(a).ok()),
                    None => e.and_then(|e| e.absolute),
                },
                alt: match row {
                    Some(r) => r.alt.and_then(pair),
                    None => e.and_then(|e| e.alt),
                },
                // Rows keep their ids when they move: a listed episode
                // names the same row; a whole season's names the moved one.
                id: match e {
                    Some(e) => e.id.clone(),
                    None => id.map(str::to_string),
                },
            })
        })
        .collect();
    (new_season != season || out != episodes).then_some((new_season, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(id: &str, from: (i64, i64), to: (i64, i64)) -> EpisodeMove {
        EpisodeMove {
            id: id.into(),
            from,
            to,
        }
    }

    fn ep(number: u32, season: Option<u32>) -> TargetEpisode {
        TargetEpisode {
            number,
            season,
            title: String::new(),
            absolute: None,
            alt: None,
            id: None,
        }
    }

    /// Absolute 1..6 to seasons 3 + 3.
    fn split() -> (Vec<EpisodeMove>, HashMap<String, Row>) {
        let mut moves = Vec::new();
        let mut rows = HashMap::new();
        for n in 1..=6 {
            let to = if n <= 3 { (1, n) } else { (2, n - 3) };
            moves.push(mv(&format!("e{n}"), (1, n), to));
            rows.insert(
                format!("e{n}"),
                Row {
                    title: format!("T{n}"),
                    absolute: Some(n),
                    alt: Some((1, n)),
                },
            );
        }
        (moves, rows)
    }

    #[test]
    fn a_listed_episode_follows_its_row_and_takes_its_alt() {
        let (moves, rows) = split();
        let (season, eps) = remap_target(1, &[ep(5, None)], &moves, &rows).expect("moved");
        assert_eq!(season, 2);
        assert_eq!(eps.len(), 1);
        assert_eq!((eps[0].season, eps[0].number), (None, 2));
        assert_eq!(eps[0].alt, Some([1, 5]));
        assert_eq!(eps[0].absolute, Some(5));
    }

    #[test]
    fn a_list_spread_over_seasons_names_the_other_season() {
        let (moves, rows) = split();
        let (season, eps) = remap_target(1, &[ep(3, None), ep(4, None)], &moves, &rows).unwrap();
        assert_eq!(season, 1);
        let places: Vec<_> = eps.iter().map(|e| (e.season, e.number)).collect();
        assert_eq!(places, vec![(None, 3), (Some(2), 1)]);
        // And back: both land in season 1 again.
        let back: Vec<EpisodeMove> = moves.iter().map(|m| mv(&m.id, m.to, m.from)).collect();
        let (season, eps) = remap_target(1, &eps, &back, &rows).unwrap();
        assert_eq!(season, 1);
        let places: Vec<_> = eps.iter().map(|e| (e.season, e.number)).collect();
        assert_eq!(places, vec![(None, 3), (None, 4)]);
    }

    #[test]
    fn a_whole_season_split_becomes_a_list_and_a_whole_one_stays_whole() {
        let (moves, rows) = split();
        let (season, eps) = remap_target(1, &[], &moves, &rows).unwrap();
        assert_eq!(season, 1);
        let places: Vec<_> = eps.iter().map(|e| (e.season, e.number)).collect();
        assert_eq!(
            places,
            vec![
                (None, 1),
                (None, 2),
                (None, 3),
                (Some(2), 1),
                (Some(2), 2),
                (Some(2), 3)
            ]
        );
        assert_eq!(eps[3].title, "T4");
        // Season 2 alone becomes season 5, whole.
        let moves: Vec<EpisodeMove> = (1..=3)
            .map(|n| mv(&format!("e{n}"), (2, n), (5, n)))
            .collect();
        assert_eq!(remap_target(2, &[], &moves, &rows), Some((5, Vec::new())));
        // Nothing moved: nothing to change.
        let still: Vec<EpisodeMove> = (1..=3)
            .map(|n| mv(&format!("e{n}"), (2, n), (2, n)))
            .collect();
        assert_eq!(remap_target(2, &[], &still, &rows), None);
        assert_eq!(
            remap_target(2, &[ep(1, None)], &still, &HashMap::new()),
            None
        );
    }
}
