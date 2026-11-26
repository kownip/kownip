//! Refreshing a series with its seasons and episodes. Port of
//! `internal/catalog/metadata/series.go`.

use super::merge::{build_episode_update, build_series_update, merge_series_infos};
use super::service::complete_series;
use super::titles::{
    episode_provider_id, first_url, link_title, season_provider_id, series_title, year_of_date,
};
use super::Service;
use super::{
    EpisodeInfo, Error, LibraryRefreshResult, Outcome, Progress, Provider, Query, Result,
    SeasonInfo, SeriesInfo, SeriesProvider,
};
use crate::catalog::TitleMetadata;
use crate::catalog::{self, Episode, Season};

/// Names the series' titles_metadata row, under which season and episode rows
/// are stored.
pub(super) struct TitleParent {
    /// Empty when the store keeps no title metadata.
    pub id: String,
    pub provider: String,
    pub external_id: String,
}

/// What a guide is saved under.
#[derive(Clone, Copy)]
enum GuideTarget<'a> {
    /// A library series, through its linked metadata row.
    Series(&'a str),
    /// A `titles_metadata` series row, with or without a library.
    Title(&'a str),
}

/// The provider and series id a guide is stored under.
#[derive(Clone, Copy)]
struct GuideIds<'a> {
    provider: &'a str,
    external_id: &'a str,
}

/// The thumb and still image kinds for two optional URLs.
fn still_kinds(thumb_url: String, large_url: String) -> Vec<super::images::ImageKinds> {
    let url_ref = |url: String| {
        if url.is_empty() {
            Vec::new()
        } else {
            vec![super::ImageRef {
                url,
                ..super::ImageRef::default()
            }]
        }
    };
    vec![
        super::images::ImageKinds {
            kind: catalog::IMAGE_THUMB.to_string(),
            refs: url_ref(thumb_url),
        },
        super::images::ImageKinds {
            kind: catalog::IMAGE_STILL.to_string(),
            refs: url_ref(large_url),
        },
    ]
}

impl GuideTarget<'_> {
    fn id(&self) -> &str {
        match self {
            GuideTarget::Series(id) | GuideTarget::Title(id) => id,
        }
    }
}

impl Service {
    /// Looks the series up at every configured series provider and, if any
    /// match, applies the merged metadata and then the episodes of each stored
    /// season. Go's `(Outcome, error)` pair: `Matched` with the error that
    /// stopped it once the metadata is applied (handoff O15).
    pub async fn refresh_series(
        &self,
        series_id: &str,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> super::RefreshOutcome {
        // Rejected up front: the id becomes a directory name under data_dir.
        if !super::service::safe_id(series_id) {
            return (
                None,
                Some(Error::message(format!(
                    "metadata: invalid series id {series_id:?}"
                ))),
            );
        }
        let series = match self.store.get_series(series_id).await {
            Ok(series) => series,
            Err(e) => {
                return (
                    None,
                    Some(Error::Catalog(e).context("metadata: get series")),
                )
            }
        };
        if series.match_status == catalog::MATCH_MANUAL {
            return (Some(Outcome::Skipped), None);
        }
        let stored = match self
            .store
            .external_ids(catalog::OWNER_SERIES, series_id)
            .await
        {
            Ok(stored) => stored,
            Err(e) => {
                return (
                    None,
                    Some(Error::Catalog(e).context("metadata: external ids")),
                )
            }
        };

        let mut infos: Vec<SeriesInfo> = Vec::new();
        let mut matches: Vec<(std::sync::Arc<dyn Provider>, SeriesInfo)> = Vec::new();
        let mut used = 0;
        for provider in self.providers.iter() {
            if !self.routing.serves(provider.name(), super::Kind::Series) {
                continue;
            }
            let Some(sp) = provider.as_series() else {
                continue;
            };
            let looked = self
                .lookup_series(
                    provider.as_ref(),
                    sp,
                    &series,
                    stored.get(provider.name()).cloned(),
                )
                .await;
            let (info, configured) = match looked {
                Ok(value) => value,
                Err(e) => {
                    return (
                        None,
                        Some(e.context(&format!("metadata: {}", provider.name()))),
                    )
                }
            };
            if !configured {
                continue;
            }
            used += 1;
            if let Some(info) = info {
                matches.push((std::sync::Arc::clone(provider), info.clone()));
                infos.push(info);
            }
        }
        if used == 0 {
            return (Some(Outcome::Skipped), None);
        }
        if infos.is_empty() {
            return (Some(Outcome::Unmatched), None);
        }

        let merged = merge_series_infos(&infos);
        let update = match build_series_update(&series, &merged) {
            Ok(update) => update,
            Err(e) => {
                return (
                    None,
                    Some(Error::Catalog(e).context("metadata: build update")),
                )
            }
        };
        if let Err(e) = self.store.apply_series_metadata(series_id, &update).await {
            return (None, Some(Error::Catalog(e).context("metadata: apply")));
        }

        // From here the series is matched: Go reports that outcome together
        // with any later failure.
        for (name, value) in &merged.other_ids {
            if let Err(e) = self
                .store
                .set_external_id(catalog::OWNER_SERIES, series_id, name, value)
                .await
            {
                return (
                    Some(Outcome::Matched),
                    Some(Error::Catalog(e).context(&format!("metadata: set external id {name}"))),
                );
            }
        }
        for info in &infos {
            if let Some(credits) = &info.credits {
                if let Err(e) = self
                    .store
                    .replace_credits(catalog::OWNER_SERIES, series_id, &info.provider, credits)
                    .await
                {
                    return (
                        Some(Outcome::Matched),
                        Some(Error::Catalog(e).context("metadata: replace series credits")),
                    );
                }
            }
            if let Err(e) = self
                .store
                .set_external_id(
                    catalog::OWNER_SERIES,
                    series_id,
                    &info.provider,
                    &info.external_id,
                )
                .await
            {
                return (
                    Some(Outcome::Matched),
                    Some(
                        Error::Catalog(e)
                            .context(&format!("metadata: set external id {}", info.provider)),
                    ),
                );
            }
            if !info.raw.is_empty() {
                if let Err(e) = self
                    .store
                    .save_series_provider_data(series_id, &info.provider, (self.now)(), &info.raw)
                    .await
                {
                    return (
                        Some(Outcome::Matched),
                        Some(
                            Error::Catalog(e).context(&format!(
                                "metadata: save provider data {}",
                                info.provider
                            )),
                        ),
                    );
                }
            }
        }

        let Some((provider, first)) = matches.first() else {
            return (Some(Outcome::Matched), None);
        };
        let series_meta =
            match link_title(self, catalog::OWNER_SERIES, series_id, series_title(first)).await {
                Ok(series_meta) => series_meta,
                Err(e) => return (Some(Outcome::Matched), Some(e)),
            };
        // The guide row keeps the other providers' ids too, so a request for
        // the show can search by its TVDB or IMDb id.
        super::titles::keep_title_ids(self, catalog::OWNER_SERIES, &series_meta, &merged.other_ids)
            .await;
        // Seasons and episodes come from the highest-priority provider that
        // matched, because a season's episodes belong to one numbering.
        let Some(sp) = provider.as_series() else {
            return (Some(Outcome::Matched), None);
        };
        if let Err(e) = self
            .refresh_seasons(series_id, &series_meta, sp, first, cancel)
            .await
        {
            return (Some(Outcome::Matched), Some(e));
        }
        if let Err(e) = self
            .refresh_images_for(
                catalog::OWNER_SERIES,
                series_id,
                vec![
                    super::images::ImageKinds {
                        kind: catalog::IMAGE_POSTER.to_string(),
                        refs: merged.posters.clone(),
                    },
                    super::images::ImageKinds {
                        kind: catalog::IMAGE_BACKDROP.to_string(),
                        refs: merged.backdrops.clone(),
                    },
                    super::images::ImageKinds {
                        kind: catalog::IMAGE_LOGO.to_string(),
                        refs: merged.logos.clone(),
                    },
                ],
                cancel,
            )
            .await
        {
            return (Some(Outcome::Matched), Some(e));
        }
        // Downloads fail quietly on cancel; surface it so callers stop.
        let error = cancel.is_cancelled().then_some(Error::Canceled);
        if error.is_none() {
            if let Err(error) = self.clean_stills().await {
                tracing::warn!(%error, "metadata: still cleanup failed");
            }
        }
        (Some(Outcome::Matched), error)
    }

    /// Finds the series at one provider.
    async fn lookup_series(
        &self,
        provider: &dyn Provider,
        sp: &dyn SeriesProvider,
        series: &catalog::Series,
        stored_id: Option<String>,
    ) -> Result<(Option<SeriesInfo>, bool)> {
        let query = Query {
            title: series.title.clone(),
            year: series.year,
        };
        if let Some(stored_id) = stored_id.filter(|id| !id.is_empty()) {
            match sp.series(&stored_id).await {
                Ok(info) => return Ok((Some(complete_series(info, provider, &stored_id)), true)),
                Err(e) if e.is_not_configured() => return Ok((None, false)),
                Err(e) if e.is_not_found() => {
                    tracing::info!(
                        provider = provider.name(),
                        series = %series.id,
                        "stored external id not found, searching"
                    );
                }
                Err(e) => return Err(e),
            }
        }
        let candidates = match sp.search_series(&query).await {
            Ok(candidates) => candidates,
            Err(e) if e.is_not_configured() => return Ok((None, false)),
            Err(e) => return Err(e),
        };
        let Some(candidate) = super::matcher::choose_candidate(&query, &candidates) else {
            return Ok((None, true));
        };
        match sp.series(&candidate.external_id).await {
            Ok(info) => Ok((
                Some(complete_series(info, provider, &candidate.external_id)),
                true,
            )),
            Err(e) if e.is_not_configured() => Ok((None, false)),
            Err(e) if e.is_not_found() => Ok((None, true)),
            Err(e) => Err(e),
        }
    }

    /// Applies each stored season's provider details, matching episodes by
    /// season and episode number.
    async fn refresh_seasons(
        &self,
        series_id: &str,
        series_meta: &str,
        sp: &dyn SeriesProvider,
        info: &SeriesInfo,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let seasons = self
            .store
            .list_seasons(series_id)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: list seasons"))?;
        let owned: Vec<i64> = seasons.iter().map(|s| s.number).collect();
        let mut guide: std::collections::BTreeMap<i64, SeasonInfo> =
            std::collections::BTreeMap::new();
        for season in seasons {
            if cancel.is_cancelled() {
                return Err(Error::Canceled);
            }
            let season_info = match sp.season(&info.external_id, season.number).await {
                Ok(info) => info,
                Err(e) if e.is_not_found() => {
                    tracing::info!(
                        series = series_id,
                        season = season.number,
                        "season not found at provider"
                    );
                    continue;
                }
                Err(e) => {
                    return Err(e.context(&format!(
                        "metadata: {}: season {}",
                        info.provider, season.number
                    )))
                }
            };
            guide.insert(season.number, season_info.clone());
            if let Some(credits) = &season_info.credits {
                self.store
                    .replace_credits(catalog::OWNER_SEASON, &season.id, &info.provider, credits)
                    .await
                    .map_err(|e| Error::Catalog(e).context("metadata: replace season credits"))?;
            }
            let episodes = self
                .store
                .list_episodes(&season.id)
                .await
                .map_err(|e| Error::Catalog(e).context("metadata: list episodes"))?;
            let parent = TitleParent {
                id: series_meta.to_string(),
                provider: info.provider.clone(),
                external_id: info.external_id.clone(),
            };
            self.apply_season(&season, &season_info, &episodes, &parent, cancel)
                .await?;
        }
        self.save_guide(
            GuideTarget::Series(series_id),
            sp,
            info,
            &owned,
            guide,
            cancel,
        )
        .await?;
        self.refresh_episode_credits(series_id, sp, info, cancel)
            .await
    }

    /// Stores the credits of every matched episode row, file or not: the
    /// guide rows `save_guide` creates have none until now. Unmatched rows
    /// are skipped, as the provider does not list their numbers.
    async fn refresh_episode_credits(
        &self,
        series_id: &str,
        sp: &dyn SeriesProvider,
        info: &SeriesInfo,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let Some(credits_provider) = sp.as_episode_credits() else {
            return Ok(());
        };
        let seasons = self
            .store
            .list_seasons(series_id)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: list seasons"))?;
        for season in seasons {
            let episodes = self
                .store
                .list_episodes(&season.id)
                .await
                .map_err(|e| Error::Catalog(e).context("metadata: list episodes"))?;
            for episode in episodes {
                if cancel.is_cancelled() {
                    return Err(Error::Canceled);
                }
                if episode.match_status == catalog::MATCH_UNMATCHED {
                    continue;
                }
                let credits = match credits_provider
                    .episode_credits(&info.external_id, season.number, episode.number)
                    .await
                {
                    Ok(credits) => credits,
                    Err(e) if e.is_not_found() => {
                        tracing::warn!(
                            series = series_id,
                            season = season.number,
                            episode = episode.number,
                            "episode credits not found at provider"
                        );
                        continue;
                    }
                    Err(e) => {
                        return Err(Error::Message(format!(
                            "metadata: episode {} credits: {e}",
                            episode.number
                        )))
                    }
                };
                self.store
                    .replace_credits(
                        catalog::OWNER_EPISODE,
                        &episode.id,
                        &info.provider,
                        &credits,
                    )
                    .await
                    .map_err(|e| Error::Catalog(e).context("metadata: replace episode credits"))?;
            }
        }
        Ok(())
    }

    /// Writes the guide provider's details into the owned episodes the first
    /// provider's list (`listed`) cannot match, so the stored row holds the
    /// right title instead of the scan's bare one. Locked fields stay.
    async fn apply_guide_titles(
        &self,
        series_id: &str,
        listed: &[catalog::GuideSeason],
        found: &[catalog::GuideSeason],
    ) -> Result<()> {
        let seasons = self
            .store
            .list_seasons(series_id)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: list seasons"))?;
        for season in seasons {
            let in_listed = |number: i64| {
                listed
                    .iter()
                    .find(|s| s.number == season.number)
                    .is_some_and(|s| s.episodes.iter().any(|e| e.number == number))
            };
            let Some(guided) = found.iter().find(|s| s.number == season.number) else {
                continue;
            };
            let episodes = self
                .store
                .list_episodes(&season.id)
                .await
                .map_err(|e| Error::Catalog(e).context("metadata: list episodes"))?;
            for episode in episodes.iter().filter(|e| !in_listed(e.number)) {
                let Some(g) = guided
                    .episodes
                    .iter()
                    .find(|g| g.number == episode.number && !g.title.is_empty())
                else {
                    continue;
                };
                let pick = |new: &str, old: &str| {
                    if new.is_empty() {
                        old.to_string()
                    } else {
                        new.to_string()
                    }
                };
                let update = catalog::EpisodeUpdate {
                    absolute_number: if g.absolute_number == 0 {
                        episode.absolute_number
                    } else {
                        g.absolute_number
                    },
                    title: g.title.clone(),
                    overview: pick(&g.overview, &episode.overview),
                    air_date: pick(&g.air_date, &episode.air_date),
                    runtime_s: if g.runtime_s == 0 {
                        episode.runtime_s
                    } else {
                        g.runtime_s
                    },
                    match_status: catalog::MATCH_MATCHED.to_string(),
                };
                self.store
                    .apply_episode_metadata(&episode.id, &update)
                    .await
                    .map_err(|e| {
                        Error::Catalog(e)
                            .context(&format!("metadata: apply guide episode {}", episode.number))
                    })?;
            }
        }
        Ok(())
    }

    fn guide_name(&self) -> &str {
        self.guide.as_ref().map_or("", |g| g.name())
    }

    /// Stores the series' full season and episode list. The metadata provider's
    /// own list is used when it covers the library's seasons. When it does not
    /// (TMDB folds a multi-cour show into one long season), an aired-order
    /// grouping from the same provider is tried, then the guide provider's
    /// list, and last the provider's own list.
    async fn save_guide(
        &self,
        target: GuideTarget<'_>,
        sp: &dyn SeriesProvider,
        info: &SeriesInfo,
        owned: &[i64],
        mut guide: std::collections::BTreeMap<i64, SeasonInfo>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        // `guide` holds the seasons `apply_season` already applied.
        let handled: Vec<i64> = guide.keys().copied().collect();
        // A season the provider failed on leaves the guide short; it must not
        // delete the rows of the episodes it would have listed.
        let mut complete = true;
        let listed: Vec<i64> = info.seasons.iter().map(|s| s.number).collect();
        for number in &listed {
            let number = *number;
            if guide.contains_key(&number) {
                continue;
            }
            if cancel.is_cancelled() {
                return Err(Error::Canceled);
            }
            match sp.season(&info.external_id, number).await {
                Ok(season_info) => {
                    guide.insert(number, season_info);
                }
                Err(e) if e.is_not_found() => {}
                // A season only the guide lists must not fail the refresh of
                // the titles the library holds.
                Err(e) if !e.is_not_configured() && !matches!(e, Error::Canceled) => {
                    complete = false;
                    tracing::warn!(
                        series = target.id(),
                        season = number,
                        error = %e,
                        "guide season skipped"
                    );
                }
                Err(e) => {
                    return Err(e.context(&format!(
                        "metadata: {}: guide season {number}",
                        info.provider
                    )))
                }
            }
        }
        let mut seasons: Vec<catalog::GuideSeason> = guide
            .into_iter()
            .map(|(number, season)| {
                let title = if season.title.is_empty() {
                    info.seasons
                        .iter()
                        .find(|s| s.number == number)
                        .map(|s| s.title.clone())
                        .unwrap_or_default()
                } else {
                    season.title.clone()
                };
                catalog::GuideSeason {
                    number,
                    title,
                    overview: season.overview.clone(),
                    air_date: season.air_date.clone(),
                    episode_count: season.episodes.len() as i64,
                    episodes: season
                        .episodes
                        .iter()
                        .map(|e| catalog::GuideEpisode {
                            number: e.number,
                            absolute_number: e.absolute_number,
                            title: e.title.clone(),
                            overview: e.overview.clone(),
                            air_date: e.air_date.clone(),
                            runtime_s: e.runtime_s,
                            still_url: e.stills.first().map(|s| s.url.clone()).unwrap_or_default(),
                            large_still_url: e
                                .large_stills
                                .first()
                                .map(|s| s.url.clone())
                                .unwrap_or_default(),
                            ..catalog::GuideEpisode::default()
                        })
                        .collect(),
                }
            })
            .collect();

        let library_top = owned.iter().copied().filter(|n| *n > 0).max().unwrap_or(0);
        let covered = owned.iter().filter(|n| **n > 0).all(|n| listed.contains(n));
        if !covered {
            let mut better: Option<Vec<catalog::GuideSeason>> = None;
            if let Some(groups) = sp.as_season_groups() {
                match groups.season_groups(&info.external_id, library_top).await {
                    Ok(found) => better = found,
                    Err(e) if matches!(e, Error::Canceled) => return Err(e),
                    Err(e) => tracing::warn!(
                        series = target.id(),
                        error = %e,
                        "season groups failed"
                    ),
                }
            }
            if better.is_none() {
                if let (Some(guide), Some(id)) =
                    (&self.guide, info.other_ids.get(self.guide_name()))
                {
                    match guide.guide(id).await {
                        // The guide provider's list replaces the whole guide,
                        // specials included.
                        Ok(found) if !found.is_empty() => {
                            if let GuideTarget::Series(series_id) = target {
                                self.apply_guide_titles(series_id, &seasons, &found).await?;
                            }
                            let ids = GuideIds {
                                provider: guide.name(),
                                external_id: id,
                            };
                            return self
                                .store_guide(target, ids, &found, &handled, complete, cancel)
                                .await;
                        }
                        Ok(_) => {}
                        Err(e) if e.is_not_configured() => {}
                        Err(e) if matches!(e, Error::Canceled) => return Err(e),
                        Err(e) => tracing::warn!(
                            series = target.id(),
                            error = %e,
                            "guide provider failed, using the metadata provider's seasons"
                        ),
                    }
                }
            }
            if let Some(found) = better {
                // The grouping holds the numbered seasons; specials stay as the
                // provider lists them.
                seasons.retain(|s| s.number == 0);
                seasons.extend(found);
                seasons.sort_by_key(|s| s.number);
            }
        }
        let ids = GuideIds {
            provider: &info.provider,
            external_id: &info.external_id,
        };
        self.store_guide(target, ids, &seasons, &handled, complete, cancel)
            .await
    }

    /// Marks a title as wanted and fetches its guide and episode thumbnails,
    /// as a refresh does for a series a library holds. The row is kept by the
    /// cache sweep until the mark is cleared.
    pub async fn want_title(
        &self,
        metadata_id: &str,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let Some(titles) = self.store.titles() else {
            return Ok(());
        };
        let title = titles
            .get_title_metadata(metadata_id)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: get title"))?;
        if title.kind != catalog::TITLE_SERIES {
            return Err(Error::message("metadata: only a series has a guide"));
        }
        titles
            .set_title_wanted(metadata_id, true)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: mark title wanted"))?;
        self.fetch_title_guide(metadata_id, cancel).await
    }

    /// Fetches and stores the guide (seasons and episodes) of the series
    /// titles_metadata row `metadata_id`, without marking it wanted. The
    /// request options read the seasons from it.
    pub async fn fetch_title_guide(
        &self,
        metadata_id: &str,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let Some(titles) = self.store.titles() else {
            return Ok(());
        };
        let title = titles
            .get_title_metadata(metadata_id)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: get title"))?;
        if title.kind != catalog::TITLE_SERIES {
            return Err(Error::message("metadata: only a series has a guide"));
        }
        let Some(provider) = self.providers.iter().find(|p| p.name() == title.provider) else {
            return Err(Error::message(format!(
                "metadata: provider {} is not configured",
                title.provider
            )));
        };
        let Some(sp) = provider.as_series() else {
            return Err(Error::message("metadata: provider has no series support"));
        };
        let info = sp.series(&title.provider_id).await?;
        self.save_guide(
            GuideTarget::Title(metadata_id),
            sp,
            &info,
            &[],
            std::collections::BTreeMap::new(),
            cancel,
        )
        .await
    }

    /// Saves the guide. For a library series every listed episode gets its own
    /// row (see [`Self::store_library_guide`]). For a cached or wanted title it
    /// downloads the still of every listed episode to its guide row. A failed
    /// download is logged and leaves the episode without one.
    ///
    /// `handled` lists the seasons `apply_season` already applied in this
    /// refresh. `complete` is false when the guide may miss listed seasons.
    async fn store_guide(
        &self,
        target: GuideTarget<'_>,
        ids: GuideIds<'_>,
        seasons: &[catalog::GuideSeason],
        handled: &[i64],
        complete: bool,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let stored = match target {
            GuideTarget::Series(series_id) => {
                self.store
                    .replace_series_guide(series_id, ids.provider, ids.external_id, seasons)
                    .await
            }
            GuideTarget::Title(metadata_id) => match self.store.titles() {
                Some(titles) => {
                    titles
                        .replace_title_guide(metadata_id, ids.provider, ids.external_id, seasons)
                        .await
                }
                None => Ok(catalog::GuideStored::default()),
            },
        }
        .map_err(|e| Error::Catalog(e).context("metadata: replace series guide"))?;
        self.remove_image_files(&stored.removed_paths);
        if let GuideTarget::Series(series_id) = target {
            return self
                .store_library_guide(series_id, seasons, handled, complete, cancel)
                .await;
        }
        for still in stored.stills {
            if cancel.is_cancelled() {
                return Err(Error::Canceled);
            }
            self.refresh_images_for(
                catalog::OWNER_METADATA,
                &still.id,
                still_kinds(still.thumb_url, still.large_url),
                cancel,
            )
            .await?;
        }
        Ok(())
    }

    /// Gives a library series a row for every episode the guide lists, with or
    /// without a file (unless the setting is off, then only for episodes with a
    /// file). A created row, and a row in a season `apply_season` did not
    /// handle, takes its details and stills from the guide. Then it drops the
    /// episodes the guide no longer lists and the `metadata` stills older
    /// refreshes stored for the guide rows.
    async fn store_library_guide(
        &self,
        series_id: &str,
        seasons: &[catalog::GuideSeason],
        handled: &[i64],
        complete: bool,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let keep = *self.keep_missing.load();
        let old = self
            .store
            .delete_guide_images(series_id)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: delete guide images"))?;
        self.remove_image_files(&old);
        let rows = self
            .store
            .ensure_guide_episodes(series_id, seasons, keep)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: create guide episodes"))?;
        for row in rows {
            if cancel.is_cancelled() {
                return Err(Error::Canceled);
            }
            if !row.created && handled.contains(&row.season_number) {
                continue;
            }
            let Some(listed) = seasons
                .iter()
                .find(|s| s.number == row.season_number)
                .and_then(|s| s.episodes.iter().find(|e| e.number == row.episode.number))
            else {
                continue;
            };
            let info = EpisodeInfo {
                number: listed.number,
                absolute_number: listed.absolute_number,
                title: listed.title.clone(),
                overview: listed.overview.clone(),
                air_date: listed.air_date.clone(),
                runtime_s: listed.runtime_s,
                ..EpisodeInfo::default()
            };
            let update = build_episode_update(&row.episode, &info);
            self.store
                .apply_episode_metadata(&row.episode.id, &update)
                .await
                .map_err(|e| {
                    Error::Catalog(e).context(&format!("metadata: apply episode {}", listed.number))
                })?;
            if !keep && !row.episode.has_file {
                continue;
            }
            self.refresh_images_for(
                catalog::OWNER_EPISODE,
                &row.episode.id,
                still_kinds(listed.still_url.clone(), listed.large_still_url.clone()),
                cancel,
            )
            .await?;
        }
        if complete {
            let gone = self
                .store
                .drop_unlisted_episodes(series_id, seasons)
                .await
                .map_err(|e| Error::Catalog(e).context("metadata: drop unlisted episodes"))?;
            self.remove_image_files(&gone);
        }
        Ok(())
    }

    /// Deletes the episodes that have no file, with their details, stills and
    /// credits, when the setting is off. Run when the setting changes.
    pub async fn clean_episodes_without_files(&self) -> Result<()> {
        if *self.keep_missing.load() {
            return Ok(());
        }
        let paths = self
            .store
            .delete_episodes_without_files()
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: delete episodes without files"))?;
        self.remove_image_files(&paths);
        Ok(())
    }

    /// Applies one provider season to a stored season and its episodes.
    async fn apply_season(
        &self,
        season: &Season,
        season_info: &SeasonInfo,
        episodes: &[Episode],
        parent: &TitleParent,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        if !parent.id.is_empty() {
            let title = if season_info.title.is_empty() {
                format!("Season {}", season.number)
            } else {
                season_info.title.clone()
            };
            link_title(
                self,
                catalog::OWNER_SEASON,
                &season.id,
                TitleMetadata {
                    kind: catalog::TITLE_SEASON.to_string(),
                    provider: parent.provider.clone(),
                    provider_id: season_provider_id(&parent.external_id, season.number),
                    parent_id: parent.id.clone(),
                    title,
                    overview: season_info.overview.clone(),
                    date: season_info.air_date.clone(),
                    year: year_of_date(&season_info.air_date),
                    season_number: season.number,
                    poster_url: first_url(&season_info.posters),
                    ..TitleMetadata::default()
                },
            )
            .await?;
        }
        self.refresh_images_for(
            catalog::OWNER_SEASON,
            &season.id,
            vec![super::images::ImageKinds {
                kind: catalog::IMAGE_POSTER.to_string(),
                refs: season_info.posters.clone(),
            }],
            cancel,
        )
        .await?;

        let mut by_number: std::collections::BTreeMap<i64, &EpisodeInfo> =
            std::collections::BTreeMap::new();
        for episode in &season_info.episodes {
            by_number.entry(episode.number).or_insert(episode);
        }
        for episode in episodes {
            let Some(provider_episode) = by_number.get(&episode.number) else {
                continue;
            };
            let update = build_episode_update(episode, provider_episode);
            self.store
                .apply_episode_metadata(&episode.id, &update)
                .await
                .map_err(|e| {
                    Error::Catalog(e)
                        .context(&format!("metadata: apply episode {}", episode.number))
                })?;
            if !parent.id.is_empty() && !provider_episode.title.is_empty() {
                link_title(
                    self,
                    catalog::OWNER_EPISODE,
                    &episode.id,
                    TitleMetadata {
                        kind: catalog::TITLE_EPISODE.to_string(),
                        provider: parent.provider.clone(),
                        provider_id: episode_provider_id(
                            &parent.external_id,
                            season.number,
                            provider_episode.number,
                        ),
                        parent_id: parent.id.clone(),
                        title: provider_episode.title.clone(),
                        overview: provider_episode.overview.clone(),
                        date: provider_episode.air_date.clone(),
                        year: year_of_date(&provider_episode.air_date),
                        runtime_s: provider_episode.runtime_s,
                        season_number: season.number,
                        episode_number: provider_episode.number,
                        poster_url: first_url(&provider_episode.stills),
                        ..TitleMetadata::default()
                    },
                )
                .await?;
            }
            self.refresh_images_for(
                catalog::OWNER_EPISODE,
                &episode.id,
                vec![
                    super::images::ImageKinds {
                        kind: catalog::IMAGE_THUMB.to_string(),
                        refs: provider_episode.stills.clone(),
                    },
                    super::images::ImageKinds {
                        kind: catalog::IMAGE_STILL.to_string(),
                        refs: provider_episode.large_stills.clone(),
                    },
                ],
                cancel,
            )
            .await?;
        }
        Ok(())
    }

    /// Refreshes every series of a shows library one after another. Go's
    /// `(Result, error)`; returns `Canceled` when the refresh was cancelled.
    pub async fn refresh_series_library(
        &self,
        library_id: &str,
        cancel: &tokio_util::sync::CancellationToken,
        report: &(dyn Fn(Progress) + Send + Sync),
    ) -> (LibraryRefreshResult, Option<Error>) {
        let mut result = LibraryRefreshResult::default();
        let series = match self.store.list_series(library_id).await {
            Ok(series) => series,
            Err(e) => {
                return (
                    result,
                    Some(Error::Catalog(e).context("metadata: list series")),
                )
            }
        };
        let total = series.len() as i64;
        report(Progress { done: 0, total });
        for (i, show) in series.iter().enumerate() {
            if cancel.is_cancelled() {
                return (result, Some(Error::Canceled));
            }
            let (outcome, error) = self.refresh_series(&show.id, cancel).await;
            match error {
                Some(_) if cancel.is_cancelled() => {
                    if outcome == Some(Outcome::Matched) {
                        result.matched += 1;
                    }
                    return (result, Some(Error::Canceled));
                }
                Some(e) => {
                    result.failed += 1;
                    result.add_error(format!("{} ({}): {e}", show.title, show.id));
                }
                None => match outcome {
                    Some(Outcome::Matched) => result.matched += 1,
                    Some(Outcome::Unmatched) => result.unmatched += 1,
                    _ => result.skipped += 1,
                },
            }
            report(Progress {
                done: i as i64 + 1,
                total,
            });
        }
        tracing::info!(
            matched = result.matched,
            unmatched = result.unmatched,
            skipped = result.skipped,
            failed = result.failed,
            "metadata: finished"
        );
        (result, None)
    }
}
