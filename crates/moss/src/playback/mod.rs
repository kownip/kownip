//! What the playback endpoints share: the identity of the user a request
//! belongs to, and the episode that follows another. Port of
//! `internal/playback`.

pub mod activity;
pub mod admission;
pub mod mediabytes;
pub mod progress;
pub mod selection;
pub mod sessions;
pub mod signedlink;
pub mod start;

use serde::{Deserialize, Serialize};

use crate::catalog::{self, Store};
use crate::platform::identity;

#[cfg(test)]
mod tests;

/// The id of the user making the request, read from the identity the auth
/// middleware stored in the request. The server only mounts the routes that
/// call it behind that middleware, so a request without an identity never
/// reaches them; the empty id it would get is never a real user.
pub fn user_id(extensions: &http::Extensions) -> String {
    identity::user_from(extensions)
        .map(|u| u.id.clone())
        .unwrap_or_default()
}

/// The episode that follows another one. It is the shape both the playback
/// start response and continue-watching expose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextEpisode {
    /// The episode id.
    pub id: String,
    /// The series it belongs to.
    pub series_id: String,
    /// The season it belongs to.
    pub season_id: String,
    /// The season number.
    pub season_number: i64,
    /// The episode number within the season.
    pub number: i64,
    /// The title.
    pub title: String,
}

/// Returns the episode that follows `episode_id` in the series, or `None`.
///
/// The rule is ordering by season number, then episode number: within the same
/// season the episode with the next higher number; at the end of a season the
/// first episode of the next season by number, skipping seasons that have no
/// episodes; after the last episode of the last season there is none. Specials
/// are season 0 and therefore sort before season 1 rather than after it.
///
/// A missing episode or season is reported as "no next episode" instead of an
/// error, so a concurrent deletion cannot break playback.
/// The episode that follows `episode_id` in the store, if any.
pub async fn find_next_episode(
    store: &Store,
    episode_id: &str,
) -> catalog::Result<Option<NextEpisode>> {
    find_next_episode_on(
        store,
        &mut crate::platform::db::DbRef::Db(store.db()),
        episode_id,
    )
    .await
}

/// As [`find_next_episode`], on one held connection.
pub async fn find_next_episode_on(
    store: &Store,
    db: &mut crate::platform::db::DbRef<'_>,
    episode_id: &str,
) -> catalog::Result<Option<NextEpisode>> {
    let episode = match store.get_episode_on(db, episode_id).await {
        Ok(episode) => episode,
        Err(catalog::Error::NotFound) => return Ok(None),
        Err(e) => return Err(e),
    };
    let season = match store.get_season_on(db, &episode.season_id).await {
        Ok(season) => season,
        Err(catalog::Error::NotFound) => return Ok(None),
        Err(e) => return Err(e),
    };

    let episodes = store.list_episodes_on(db, &episode.season_id).await?;
    if let Some(next) = next_in_season(&episodes, episode.number, season.number) {
        return Ok(Some(next));
    }

    for candidate in store.list_seasons_on(db, &episode.series_id).await? {
        if candidate.number <= season.number {
            continue;
        }
        let episodes = store.list_episodes_on(db, &candidate.id).await?;
        if let Some(next) = next_in_season(&episodes, -1, candidate.number) {
            return Ok(Some(next));
        }
    }
    Ok(None)
}

/// Returns the lowest-numbered episode above `after` in `episodes`, which is
/// ordered by number. `after < 0` means "the first episode".
fn next_in_season(
    episodes: &[catalog::Episode],
    after: i64,
    season_number: i64,
) -> Option<NextEpisode> {
    for episode in episodes {
        if episode.number <= after {
            continue;
        }
        return Some(NextEpisode {
            id: episode.id.clone(),
            series_id: episode.series_id.clone(),
            season_id: episode.season_id.clone(),
            season_number,
            number: episode.number,
            title: episode.title.clone(),
        });
    }
    None
}
