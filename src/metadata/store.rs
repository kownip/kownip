//! What the metadata service needs from the catalog. Port of the `Store`
//! interface in `internal/catalog/metadata/store.go`.
//!
//! The optional capabilities Go reached with type assertions
//! (`titleStore`, `staleStore`, the credits backfill) are trait methods that
//! return the capability or `None`.

use async_trait::async_trait;

use crate::catalog::{
    self, Credit, Episode, EpisodeUpdate, Image, Library, Movie, MovieUpdate, Season, Series,
    SeriesUpdate, TitleLink, TitleMetadata,
};
use crate::timestamp::Timestamp;

/// The catalog, as a metadata refresh sees it.
#[async_trait]
pub trait Store: Send + Sync {
    /// The library, or `Err(NotFound)`.
    async fn get_library(&self, id: &str) -> catalog::Result<Library>;
    /// The owner id holding `external_id` at `provider`.
    async fn find_by_external_id(
        &self,
        owner_kind: &str,
        provider: &str,
        external_id: &str,
    ) -> catalog::Result<String>;
    /// When a provider's changes feed was last read.
    async fn provider_sync_at(
        &self,
        provider: &str,
        scope: &str,
    ) -> catalog::Result<Option<Timestamp>>;
    /// Records when a provider's changes feed was read.
    async fn set_provider_sync_at(
        &self,
        provider: &str,
        scope: &str,
        at: Timestamp,
    ) -> catalog::Result<()>;
    /// One movie.
    async fn get_movie(&self, id: &str) -> catalog::Result<Movie>;
    /// Every movie of the library, ordered by sort title.
    async fn list_movies(&self, library_id: &str) -> catalog::Result<Vec<Movie>>;
    /// Writes a movie's provider-derived columns.
    async fn apply_movie_metadata(&self, movie_id: &str, u: &MovieUpdate) -> catalog::Result<()>;
    /// Inserts or replaces the id for `(owner, provider)`.
    async fn set_external_id(
        &self,
        owner_kind: &str,
        owner_id: &str,
        provider: &str,
        external_id: &str,
    ) -> catalog::Result<()>;
    /// Provider to external id for the owner.
    async fn external_ids(
        &self,
        owner_kind: &str,
        owner_id: &str,
    ) -> catalog::Result<std::collections::BTreeMap<String, String>>;
    /// Inserts or replaces the raw payload for `(movie, provider)`.
    async fn save_provider_data(
        &self,
        movie_id: &str,
        provider: &str,
        fetched_at: Timestamp,
        payload: &[u8],
    ) -> catalog::Result<()>;
    /// Replaces all images of one kind for one owner.
    async fn replace_images(
        &self,
        owner_kind: &str,
        owner_id: &str,
        image_kind: &str,
        images: &[Image],
    ) -> catalog::Result<()>;
    /// The owner's images.
    async fn list_images(&self, owner_kind: &str, owner_id: &str) -> catalog::Result<Vec<Image>>;
    /// Stored stills with files.
    async fn stored_stills(&self) -> catalog::Result<Vec<Image>>;
    /// Images with a file but no recorded size: id and file path.
    async fn images_without_size(&self) -> catalog::Result<Vec<(String, String)>>;
    /// Records the size of an image's file.
    async fn set_image_size(&self, id: &str, bytes: i64) -> catalog::Result<()>;
    /// Clears a stored image's file reference.
    async fn evict_image(&self, id: &str) -> catalog::Result<()>;
    /// Deletes images of a kind and returns their paths.
    async fn delete_images_of_kind(&self, kind: &str) -> catalog::Result<Vec<String>>;
    /// Replaces one provider's credits for one owner; returns each credited
    /// person once with their photo URL.
    async fn replace_credits(
        &self,
        owner_kind: &str,
        owner_id: &str,
        provider: &str,
        credits: &[Credit],
    ) -> catalog::Result<Vec<catalog::PersonPhoto>>;
    /// Replaces a series' provider guide (every listed season and episode).
    async fn replace_series_guide(
        &self,
        series_id: &str,
        provider: &str,
        external_id: &str,
        seasons: &[catalog::GuideSeason],
    ) -> catalog::Result<catalog::GuideStored>;
    /// Finds (and with `create`, creates) the season and episode rows for
    /// every episode the guide lists.
    async fn ensure_guide_episodes(
        &self,
        series_id: &str,
        seasons: &[catalog::GuideSeason],
        create: bool,
    ) -> catalog::Result<Vec<catalog::GuideEpisodeRow>>;
    /// Deletes or unmatches the episodes the guide no longer lists; returns the
    /// image files of the deleted rows.
    async fn drop_unlisted_episodes(
        &self,
        series_id: &str,
        seasons: &[catalog::GuideSeason],
    ) -> catalog::Result<Vec<String>>;
    /// Moves a series' numbered episode rows to their place in a new guide
    /// (see [`catalog::Store::regroup_episodes`]); `hook` follows the moves
    /// in the same transaction.
    async fn regroup_episodes(
        &self,
        series_id: &str,
        plan: &catalog::Regroup,
        hook: Option<&dyn catalog::RegroupHook>,
    ) -> catalog::Result<catalog::Regrouped>;
    /// The series' episode order (`seasons` or `absolute`).
    async fn episode_order(&self, series_id: &str) -> catalog::Result<String>;
    /// Links each episode of a library series to its stored guide row
    /// and deletes its old per-episode rows nothing links (see
    /// [`catalog::Store::link_guide_episodes`]).
    async fn link_guide_episodes(&self, series_id: &str) -> catalog::Result<catalog::GuideLinks>;
    /// Deletes the episodes that have no file in matched series; returns the
    /// image files of the deleted rows.
    async fn delete_episodes_without_files(&self) -> catalog::Result<Vec<String>>;
    /// One series.
    async fn get_series(&self, id: &str) -> catalog::Result<Series>;
    /// Every series of the library, ordered by sort title.
    async fn list_series(&self, library_id: &str) -> catalog::Result<Vec<Series>>;
    /// Writes a series' provider-derived columns.
    async fn apply_series_metadata(&self, series_id: &str, u: &SeriesUpdate)
        -> catalog::Result<()>;
    /// Inserts or replaces the raw payload for `(series, provider)`.
    async fn save_series_provider_data(
        &self,
        series_id: &str,
        provider: &str,
        fetched_at: Timestamp,
        payload: &[u8],
    ) -> catalog::Result<()>;
    /// The series' seasons ordered by number.
    async fn list_seasons(&self, series_id: &str) -> catalog::Result<Vec<Season>>;
    /// The season's episodes ordered by number.
    async fn list_episodes(&self, season_id: &str) -> catalog::Result<Vec<Episode>>;
    /// Writes an episode's provider-derived columns.
    async fn apply_episode_metadata(
        &self,
        episode_id: &str,
        u: &EpisodeUpdate,
    ) -> catalog::Result<()>;

    /// The `titles_metadata` capability, when the store has one.
    fn titles(&self) -> Option<&dyn TitleStore> {
        None
    }

    /// The stale-title sweep capability.
    fn stale(&self) -> Option<&dyn StaleStore> {
        None
    }

    /// The credits backfill capability.
    fn credits_backfill(&self) -> Option<&dyn CreditsBackfillStore> {
        None
    }
}

/// The `titles_metadata` part of the catalog (task 13.P1).
#[async_trait]
pub trait TitleStore: Send + Sync {
    /// Inserts or updates a titles_metadata row and fills its id.
    async fn upsert_title_metadata(&self, t: &mut TitleMetadata) -> catalog::Result<()>;
    /// Points a library item at a titles_metadata row.
    async fn link_metadata(
        &self,
        owner_kind: &str,
        owner_id: &str,
        metadata_id: &str,
    ) -> catalog::Result<()>;
    /// One titles_metadata row.
    async fn get_title_metadata(&self, id: &str) -> catalog::Result<TitleMetadata>;
    /// Marks a title as wanted by a request, or clears the mark.
    async fn set_title_wanted(&self, id: &str, wanted: bool) -> catalog::Result<()>;
    /// Replaces the guide under a titles_metadata series row; returns each
    /// episode's row id with its still URL and the files of dropped rows' images.
    async fn replace_title_guide(
        &self,
        parent: &str,
        provider: &str,
        external_id: &str,
        seasons: &[catalog::GuideSeason],
    ) -> catalog::Result<catalog::GuideStored>;
}

/// The part of the catalog the cache sweep needs.
#[async_trait]
pub trait StaleStore: Send + Sync {
    /// Rows fetched before `before`, split into the library items to refresh
    /// and the unlinked discovery rows.
    async fn stale_titles(
        &self,
        before: Timestamp,
    ) -> catalog::Result<(Vec<TitleLink>, Vec<String>)>;
    /// Deletes unlinked rows; returns how many went and their image files.
    async fn delete_title_metadata(
        &self,
        ids: &[String],
    ) -> catalog::Result<catalog::titles_store::DeletedTitles>;
    /// The cached titles no library holds, with their image bytes.
    async fn cache_titles(&self) -> catalog::Result<Vec<catalog::titles_store::CachedTitle>>;
}

/// The libraries that existed when credits storage was installed.
#[async_trait]
pub trait CreditsBackfillStore: Send + Sync {
    /// The library ids still to enqueue.
    async fn credits_backfill_libraries(&self) -> catalog::Result<Vec<String>>;
    /// Records that a library's backfill was enqueued.
    async fn complete_credits_backfill_enqueue(&self, id: &str) -> catalog::Result<()>;
}

#[async_trait]
impl Store for catalog::Store {
    async fn get_library(&self, id: &str) -> catalog::Result<Library> {
        catalog::Store::get_library(self, id).await
    }

    async fn find_by_external_id(
        &self,
        owner_kind: &str,
        provider: &str,
        external_id: &str,
    ) -> catalog::Result<String> {
        catalog::Store::find_by_external_id(self, owner_kind, provider, external_id).await
    }

    async fn provider_sync_at(
        &self,
        provider: &str,
        scope: &str,
    ) -> catalog::Result<Option<Timestamp>> {
        catalog::Store::provider_sync_at(self, provider, scope).await
    }

    async fn set_provider_sync_at(
        &self,
        provider: &str,
        scope: &str,
        at: Timestamp,
    ) -> catalog::Result<()> {
        catalog::Store::set_provider_sync_at(self, provider, scope, at).await
    }

    async fn get_movie(&self, id: &str) -> catalog::Result<Movie> {
        catalog::Store::get_movie(self, id).await
    }

    async fn list_movies(&self, library_id: &str) -> catalog::Result<Vec<Movie>> {
        catalog::Store::list_movies(self, library_id).await
    }

    async fn apply_movie_metadata(&self, movie_id: &str, u: &MovieUpdate) -> catalog::Result<()> {
        catalog::Store::apply_movie_metadata(self, movie_id, u).await
    }

    async fn set_external_id(
        &self,
        owner_kind: &str,
        owner_id: &str,
        provider: &str,
        external_id: &str,
    ) -> catalog::Result<()> {
        catalog::Store::set_external_id(self, owner_kind, owner_id, provider, external_id).await
    }

    async fn external_ids(
        &self,
        owner_kind: &str,
        owner_id: &str,
    ) -> catalog::Result<std::collections::BTreeMap<String, String>> {
        catalog::Store::external_ids(self, owner_kind, owner_id).await
    }

    async fn save_provider_data(
        &self,
        movie_id: &str,
        provider: &str,
        fetched_at: Timestamp,
        payload: &[u8],
    ) -> catalog::Result<()> {
        catalog::Store::save_provider_data(self, movie_id, provider, fetched_at, payload).await
    }

    async fn replace_images(
        &self,
        owner_kind: &str,
        owner_id: &str,
        image_kind: &str,
        images: &[Image],
    ) -> catalog::Result<()> {
        catalog::Store::replace_images(self, owner_kind, owner_id, image_kind, images).await
    }

    async fn list_images(&self, owner_kind: &str, owner_id: &str) -> catalog::Result<Vec<Image>> {
        catalog::Store::list_images(self, owner_kind, owner_id).await
    }

    async fn stored_stills(&self) -> catalog::Result<Vec<Image>> {
        catalog::Store::stored_stills(self).await
    }
    async fn images_without_size(&self) -> catalog::Result<Vec<(String, String)>> {
        catalog::Store::images_without_size(self).await
    }
    async fn set_image_size(&self, id: &str, bytes: i64) -> catalog::Result<()> {
        catalog::Store::set_image_size(self, id, bytes).await
    }
    async fn evict_image(&self, id: &str) -> catalog::Result<()> {
        catalog::Store::evict_image(self, id).await
    }
    async fn delete_images_of_kind(&self, kind: &str) -> catalog::Result<Vec<String>> {
        catalog::Store::delete_images_of_kind(self, kind).await
    }

    async fn replace_credits(
        &self,
        owner_kind: &str,
        owner_id: &str,
        provider: &str,
        credits: &[Credit],
    ) -> catalog::Result<Vec<catalog::PersonPhoto>> {
        catalog::Store::replace_credits(self, owner_kind, owner_id, provider, credits).await
    }

    async fn replace_series_guide(
        &self,
        series_id: &str,
        provider: &str,
        external_id: &str,
        seasons: &[catalog::GuideSeason],
    ) -> catalog::Result<catalog::GuideStored> {
        catalog::Store::replace_series_guide(self, series_id, provider, external_id, seasons).await
    }

    async fn ensure_guide_episodes(
        &self,
        series_id: &str,
        seasons: &[catalog::GuideSeason],
        create: bool,
    ) -> catalog::Result<Vec<catalog::GuideEpisodeRow>> {
        catalog::Store::ensure_guide_episodes(self, series_id, seasons, create).await
    }

    async fn drop_unlisted_episodes(
        &self,
        series_id: &str,
        seasons: &[catalog::GuideSeason],
    ) -> catalog::Result<Vec<String>> {
        catalog::Store::drop_unlisted_episodes(self, series_id, seasons).await
    }

    async fn regroup_episodes(
        &self,
        series_id: &str,
        plan: &catalog::Regroup,
        hook: Option<&dyn catalog::RegroupHook>,
    ) -> catalog::Result<catalog::Regrouped> {
        catalog::Store::regroup_episodes(self, series_id, plan, hook).await
    }

    async fn episode_order(&self, series_id: &str) -> catalog::Result<String> {
        catalog::Store::episode_order(self, series_id).await
    }

    async fn link_guide_episodes(&self, series_id: &str) -> catalog::Result<catalog::GuideLinks> {
        catalog::Store::link_guide_episodes(self, series_id).await
    }

    async fn delete_episodes_without_files(&self) -> catalog::Result<Vec<String>> {
        catalog::Store::delete_episodes_without_files(self).await
    }

    async fn get_series(&self, id: &str) -> catalog::Result<Series> {
        catalog::Store::get_series(self, id).await
    }

    async fn list_series(&self, library_id: &str) -> catalog::Result<Vec<Series>> {
        catalog::Store::list_series(self, library_id).await
    }

    async fn apply_series_metadata(
        &self,
        series_id: &str,
        u: &SeriesUpdate,
    ) -> catalog::Result<()> {
        catalog::Store::apply_series_metadata(self, series_id, u).await
    }

    async fn save_series_provider_data(
        &self,
        series_id: &str,
        provider: &str,
        fetched_at: Timestamp,
        payload: &[u8],
    ) -> catalog::Result<()> {
        catalog::Store::save_series_provider_data(self, series_id, provider, fetched_at, payload)
            .await
    }

    async fn list_seasons(&self, series_id: &str) -> catalog::Result<Vec<Season>> {
        catalog::Store::list_seasons(self, series_id).await
    }

    async fn list_episodes(&self, season_id: &str) -> catalog::Result<Vec<Episode>> {
        catalog::Store::list_episodes(self, season_id).await
    }

    async fn apply_episode_metadata(
        &self,
        episode_id: &str,
        u: &EpisodeUpdate,
    ) -> catalog::Result<()> {
        catalog::Store::apply_episode_metadata(self, episode_id, u).await
    }

    fn titles(&self) -> Option<&dyn TitleStore> {
        Some(self)
    }

    fn stale(&self) -> Option<&dyn StaleStore> {
        Some(self)
    }

    fn credits_backfill(&self) -> Option<&dyn CreditsBackfillStore> {
        Some(self)
    }
}

#[async_trait]
impl TitleStore for catalog::Store {
    async fn upsert_title_metadata(&self, t: &mut TitleMetadata) -> catalog::Result<()> {
        catalog::Store::upsert_title_metadata(self, t).await
    }

    async fn link_metadata(
        &self,
        owner_kind: &str,
        owner_id: &str,
        metadata_id: &str,
    ) -> catalog::Result<()> {
        catalog::Store::link_metadata(self, owner_kind, owner_id, metadata_id).await
    }

    async fn get_title_metadata(&self, id: &str) -> catalog::Result<TitleMetadata> {
        catalog::Store::get_title_metadata(self, id).await
    }

    async fn set_title_wanted(&self, id: &str, wanted: bool) -> catalog::Result<()> {
        catalog::Store::set_title_wanted(self, id, wanted).await
    }

    async fn replace_title_guide(
        &self,
        parent: &str,
        provider: &str,
        external_id: &str,
        seasons: &[catalog::GuideSeason],
    ) -> catalog::Result<catalog::GuideStored> {
        catalog::Store::replace_title_guide(self, parent, provider, external_id, seasons).await
    }
}

#[async_trait]
impl StaleStore for catalog::Store {
    async fn stale_titles(
        &self,
        before: Timestamp,
    ) -> catalog::Result<(Vec<TitleLink>, Vec<String>)> {
        catalog::Store::stale_titles(self, before).await
    }

    async fn delete_title_metadata(
        &self,
        ids: &[String],
    ) -> catalog::Result<catalog::titles_store::DeletedTitles> {
        catalog::Store::delete_title_metadata(self, ids).await
    }

    async fn cache_titles(&self) -> catalog::Result<Vec<catalog::titles_store::CachedTitle>> {
        catalog::Store::cache_titles(self).await
    }
}

#[async_trait]
impl CreditsBackfillStore for catalog::Store {
    async fn credits_backfill_libraries(&self) -> catalog::Result<Vec<String>> {
        self.credits_backfill_libraries().await
    }

    async fn complete_credits_backfill_enqueue(&self, id: &str) -> catalog::Result<()> {
        self.complete_credits_backfill_enqueue(id).await
    }
}
