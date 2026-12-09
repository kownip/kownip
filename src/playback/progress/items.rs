//! The catalog view the progress handler needs. Port of
//! `internal/playback/progress/items.go`.

use async_trait::async_trait;

use super::{KIND_EPISODE, KIND_MOVIE};
use crate::catalog::browse::{
    backdrop_url, episode_still_url, episode_thumb_url, logo_url, poster_url, series_backdrop_url,
    series_logo_url, series_poster_url,
};
use crate::catalog::{
    self, Store, IMAGE_BACKDROP, IMAGE_LOGO, IMAGE_POSTER, IMAGE_STILL, IMAGE_THUMB, OWNER_EPISODE,
    OWNER_MOVIE, OWNER_SERIES,
};
use crate::playback::{NextLookup, SkippedEpisode};

/// The item data continue-watching needs to render a card. For an episode it is
/// the series title and year, because the card represents the show; the episode
/// itself is identified by id and the next episode object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// The item id.
    pub id: String,
    /// The series id, for episodes.
    pub series_id: String,
    /// The card's title.
    pub title: String,
    /// The card's year.
    pub year: i64,
    /// The episode's season number; 0 for movies.
    pub season_number: i64,
    /// The episode number within its season; 0 for movies.
    pub episode_number: i64,
    /// The library of the movie or series.
    pub library_id: String,
    /// The movie's or series' genres.
    pub genres: Vec<String>,
    /// The movie's or series' poster URL; empty when it has none.
    pub poster_url: String,
    /// The episode's still, else its thumbnail, as `getEpisode` gives it; empty
    /// for movies and for an episode with neither.
    pub still_url: String,
    /// The movie's or series' backdrop URL; empty when it has none.
    pub backdrop_url: String,
    /// The movie's or series' clear logo URL; empty when it has none.
    pub logo_url: String,
}

/// The catalog view the progress handler needs. It is deliberately
/// consumer-defined so HTTP tests do not need a database.
#[async_trait]
pub trait Items: Send + Sync {
    /// Reports which kind of owner `id` names: `(kind, exists)`.
    async fn item_kind(&self, id: &str) -> catalog::Result<(String, bool)>;
    /// Whether `file_id` belongs to the item.
    async fn file_exists(&self, kind: &str, item_id: &str, file_id: &str) -> catalog::Result<bool>;
    /// The card data for an item.
    async fn summary(&self, kind: &str, id: &str) -> catalog::Result<Summary>;
    /// The episode that follows `episode_id`.
    async fn next_episode(&self, episode_id: &str) -> catalog::Result<NextLookup>;
    /// The ids of every episode of a series in watch order: seasons by number,
    /// then episodes by number. The bool is false when the series does not
    /// exist.
    async fn series_episodes(&self, series_id: &str) -> catalog::Result<(Vec<String>, bool)>;
    /// The episodes of a series that have no file, in watch order.
    async fn series_missing(&self, _series_id: &str) -> catalog::Result<Vec<SkippedEpisode>> {
        Ok(Vec::new())
    }
}

/// Adapts the catalog store to [`Items`].
pub struct CatalogItems {
    store: std::sync::Arc<Store>,
}

impl CatalogItems {
    /// Wraps the catalog store.
    pub fn new(store: std::sync::Arc<Store>) -> CatalogItems {
        CatalogItems { store }
    }

    /// The image kinds a title has (poster, backdrop...), read as the detail
    /// routes read them: from its metadata row when it has one. One query.
    async fn art_kinds(&self, owner_kind: &str, row_id: &str) -> catalog::Result<Vec<String>> {
        Ok(self
            .store
            .list_art(owner_kind, row_id)
            .await?
            .into_iter()
            .map(|i| i.kind)
            .collect())
    }
}

/// `url` when `kinds` holds `kind`, else empty (the card leaves it out).
fn url_if(kinds: &[String], kind: &str, url: impl FnOnce() -> String) -> String {
    if kinds.iter().any(|k| k == kind) {
        url()
    } else {
        String::new()
    }
}

#[async_trait]
impl Items for CatalogItems {
    async fn item_kind(&self, id: &str) -> catalog::Result<(String, bool)> {
        match self.store.get_movie(id).await {
            Ok(_) => return Ok((KIND_MOVIE.to_string(), true)),
            Err(catalog::Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        match self.store.get_episode(id).await {
            Ok(_) => Ok((KIND_EPISODE.to_string(), true)),
            Err(catalog::Error::NotFound) => Ok((String::new(), false)),
            Err(e) => Err(e),
        }
    }

    async fn file_exists(&self, kind: &str, item_id: &str, file_id: &str) -> catalog::Result<bool> {
        let files = match kind {
            KIND_MOVIE => self.store.list_movie_files(item_id).await?,
            KIND_EPISODE => self.store.list_episode_files(item_id).await?,
            _ => return Ok(false),
        };
        Ok(files.iter().any(|file| file.id == file_id))
    }

    async fn summary(&self, kind: &str, id: &str) -> catalog::Result<Summary> {
        match kind {
            KIND_MOVIE => {
                let movie = self.store.get_movie(id).await?;
                let art = self.art_kinds(OWNER_MOVIE, &movie.id).await?;
                Ok(Summary {
                    poster_url: url_if(&art, IMAGE_POSTER, || poster_url(&movie.id)),
                    backdrop_url: url_if(&art, IMAGE_BACKDROP, || backdrop_url(&movie.id)),
                    logo_url: url_if(&art, IMAGE_LOGO, || logo_url(&movie.id)),
                    id: movie.id,
                    title: movie.title,
                    year: movie.year,
                    library_id: movie.library_id,
                    genres: movie.genres,
                    ..Summary::default()
                })
            }
            KIND_EPISODE => {
                let episode = self.store.get_episode(id).await?;
                let series = self.store.get_series(&episode.series_id).await?;
                let season = self.store.get_season(&episode.season_id).await?;
                let art = self.art_kinds(OWNER_SERIES, &series.id).await?;
                // As `getEpisode`: the still, else the thumbnail.
                let shots = self.art_kinds(OWNER_EPISODE, &episode.id).await?;
                let still = match url_if(&shots, IMAGE_STILL, || episode_still_url(&episode.id)) {
                    still if still.is_empty() => {
                        url_if(&shots, IMAGE_THUMB, || episode_thumb_url(&episode.id))
                    }
                    still => still,
                };
                Ok(Summary {
                    poster_url: url_if(&art, IMAGE_POSTER, || series_poster_url(&series.id)),
                    backdrop_url: url_if(&art, IMAGE_BACKDROP, || series_backdrop_url(&series.id)),
                    logo_url: url_if(&art, IMAGE_LOGO, || series_logo_url(&series.id)),
                    still_url: still,
                    id: episode.id,
                    series_id: series.id,
                    title: series.title,
                    year: series.year,
                    season_number: season.number,
                    episode_number: episode.number,
                    library_id: series.library_id,
                    genres: series.genres,
                })
            }
            _ => Err(catalog::Error::Message(format!(
                "progress: summary: unknown owner kind {kind:?}"
            ))),
        }
    }

    async fn next_episode(&self, episode_id: &str) -> catalog::Result<NextLookup> {
        crate::playback::find_next_episode(&self.store, episode_id).await
    }

    async fn series_episodes(&self, series_id: &str) -> catalog::Result<(Vec<String>, bool)> {
        match self.store.get_series(series_id).await {
            Ok(_) => {}
            Err(catalog::Error::NotFound) => return Ok((Vec::new(), false)),
            Err(e) => return Err(e),
        }
        let mut ids = Vec::new();
        for season in self.store.list_seasons(series_id).await? {
            for episode in self.store.list_episodes(&season.id).await? {
                ids.push(episode.id);
            }
        }
        Ok((ids, true))
    }

    async fn series_missing(&self, series_id: &str) -> catalog::Result<Vec<SkippedEpisode>> {
        let mut out = Vec::new();
        for season in self.store.list_seasons(series_id).await? {
            for episode in self.store.list_episodes(&season.id).await? {
                if !episode.has_file {
                    out.push(SkippedEpisode {
                        id: episode.id,
                        season_number: season.number,
                        number: episode.number,
                        title: episode.title,
                    });
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
#[path = "items_tests.rs"]
mod tests;
