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
            if let Some(credits_provider) = sp.as_episode_credits() {
                let available: std::collections::HashSet<i64> = season_info
                    .episodes
                    .iter()
                    .map(|episode| episode.number)
                    .collect();
                for episode in &episodes {
                    if !available.contains(&episode.number) {
                        continue;
                    }
                    let credits = credits_provider
                        .episode_credits(&info.external_id, season.number, episode.number)
                        .await
                        .map_err(|e| {
                            Error::Message(format!(
                                "metadata: episode {} credits: {e}",
                                episode.number
                            ))
                        })?;
                    self.store
                        .replace_credits(
                            catalog::OWNER_EPISODE,
                            &episode.id,
                            &info.provider,
                            &credits,
                        )
                        .await
                        .map_err(|e| {
                            Error::Catalog(e).context("metadata: replace episode credits")
                        })?;
                }
            }
        }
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
                vec![super::images::ImageKinds {
                    kind: catalog::IMAGE_THUMB.to_string(),
                    refs: provider_episode.stills.clone(),
                }],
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
