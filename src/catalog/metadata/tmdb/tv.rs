//! Series search, details and seasons. Port of
//! `internal/catalog/metadata/tmdb/tv.go`.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::catalog::metadata::{
    Alias, Candidate, EpisodeInfo, Error, ImageRef, Query, Rating, Result, SeasonInfo, SeriesInfo,
};

use super::client::pick_size;
use super::movie::year_of;
use super::{Client, BACKDROP_SIZE, POSTER_SIZE, STILL_SIZE};

#[derive(Debug, Default, Deserialize)]
struct NamedItem {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    results: Vec<SearchResult>,
}

#[derive(Debug, Default, Deserialize)]
struct SearchResult {
    #[serde(default)]
    id: i64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    name: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    first_air_date: String,
    #[serde(default)]
    popularity: f64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    original_name: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    original_language: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    overview: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    poster_path: String,
}

#[derive(Debug, Default, Deserialize)]
struct Keywords {
    #[serde(default)]
    results: Vec<NamedItem>,
}

#[derive(Debug, Default, Deserialize)]
struct ContentRatings {
    #[serde(default)]
    results: Vec<ContentRating>,
}

#[derive(Debug, Default, Deserialize)]
struct ContentRating {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    iso_3166_1: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    rating: String,
}

#[derive(Debug, Default, Deserialize)]
struct ExternalIds {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    imdb_id: String,
    #[serde(default)]
    tvdb_id: Option<i64>,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    wikidata_id: String,
}

#[derive(Debug, Default, Deserialize)]
struct AlternativeTitles {
    #[serde(default)]
    results: Vec<AltTitle>,
}

#[derive(Debug, Default, Deserialize, Clone)]
pub(crate) struct AltTitle {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    iso_3166_1: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    title: String,
    #[serde(default, rename = "type")]
    kind: String,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Translations {
    #[serde(default)]
    translations: Vec<Translation>,
}

#[derive(Debug, Default, Deserialize)]
struct Translation {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    iso_639_1: String,
    #[serde(default)]
    data: TranslationData,
}

#[derive(Debug, Default, Deserialize)]
struct TranslationData {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    title: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct Images {
    #[serde(default)]
    posters: Vec<super::movie::TmdbImage>,
    #[serde(default)]
    backdrops: Vec<super::movie::TmdbImage>,
    #[serde(default)]
    logos: Vec<super::movie::TmdbImage>,
}

#[derive(Debug, Default, Deserialize)]
struct SpokenLanguage {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    english_name: String,
}

#[derive(Debug, Default, Deserialize)]
struct SeasonSummary {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    air_date: String,
    #[serde(default)]
    episode_count: i64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    name: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    overview: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    poster_path: String,
    #[serde(default)]
    season_number: i64,
}

#[derive(Debug, Default, Deserialize)]
struct TvDetails {
    #[serde(default)]
    aggregate_credits: Option<super::credits::CreditResponse>,
    #[serde(default)]
    id: i64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    name: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    original_name: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    original_language: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    first_air_date: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    status: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    overview: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    tagline: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    homepage: String,
    #[serde(default)]
    adult: bool,
    #[serde(default)]
    vote_average: f64,
    #[serde(default)]
    vote_count: i64,
    #[serde(default)]
    genres: Vec<NamedItem>,
    #[serde(default)]
    networks: Vec<NamedItem>,
    #[serde(default)]
    production_companies: Vec<NamedItem>,
    #[serde(default)]
    production_countries: Vec<NamedItem>,
    #[serde(default)]
    spoken_languages: Vec<SpokenLanguage>,
    #[serde(default)]
    keywords: Keywords,
    #[serde(default)]
    content_ratings: ContentRatings,
    #[serde(default)]
    external_ids: ExternalIds,
    #[serde(default)]
    alternative_titles: AlternativeTitles,
    #[serde(default)]
    translations: Translations,
    #[serde(default)]
    images: Images,
    #[serde(default)]
    seasons: Vec<SeasonSummary>,
}

#[derive(Debug, Default, Deserialize)]
struct TvSeasonDetails {
    #[serde(default)]
    aggregate_credits: Option<super::credits::CreditResponse>,
    #[serde(default)]
    #[allow(dead_code)]
    id: i64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    name: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    overview: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    air_date: String,
    #[serde(default)]
    season_number: i64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    poster_path: String,
    #[serde(default)]
    episodes: Vec<EpisodeSummary>,
}

#[derive(Debug, Default, Deserialize)]
struct EpisodeSummary {
    #[serde(default)]
    id: i64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    name: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    overview: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    air_date: String,
    #[serde(default)]
    episode_number: i64,
    #[serde(default)]
    season_number: i64,
    #[serde(default)]
    runtime: i64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    still_path: String,
}

impl Client {
    /// Searches TV series; `year` is matched against the first air year.
    pub async fn search_series(&self, q: &Query) -> Result<Vec<Candidate>> {
        let mut values = BTreeMap::new();
        values.insert("query".to_string(), q.title.clone());
        values.insert("language".to_string(), self.language().to_string());
        if q.year != 0 {
            values.insert("first_air_date_year".to_string(), q.year.to_string());
        }
        let body = self.get("/search/tv", values).await?;
        let parsed: SearchResponse = serde_json::from_slice(&body)
            .map_err(|e| Error::Message(format!("tmdb: decode series search: {e}")))?;
        Ok(parsed
            .results
            .into_iter()
            .map(|x| Candidate {
                external_id: x.id.to_string(),
                title: x.name,
                year: year_of(&x.first_air_date),
                popularity: x.popularity,
                original_title: x.original_name,
                original_language: x.original_language,
                date: x.first_air_date,
                overview: x.overview,
                poster_path: x.poster_path,
            })
            .collect())
    }

    /// Fetches series details, including candidate images.
    pub async fn series(&self, external_id: &str) -> Result<SeriesInfo> {
        match external_id.parse::<u64>() {
            Ok(id) if id != 0 => {}
            _ => {
                return Err(Error::not_found(format!(
                    "tmdb: invalid series id {external_id:?}: metadata: not found"
                )))
            }
        }
        let lang = self
            .language()
            .split('-')
            .next()
            .unwrap_or_default()
            .to_string();
        let mut values = BTreeMap::new();
        values.insert("language".to_string(), self.language().to_string());
        values.insert(
            "append_to_response".to_string(),
            "keywords,images,external_ids,content_ratings,alternative_titles,translations,aggregate_credits"
                .to_string(),
        );
        values.insert("include_image_language".to_string(), format!("{lang},null"));
        let path = format!("/tv/{external_id}");
        let body = self.get(&path, values).await?;
        let d: TvDetails = serde_json::from_slice(&body)
            .map_err(|e| Error::Message(format!("tmdb: decode series {external_id}: {e}")))?;

        let mut info = SeriesInfo {
            credits: d.aggregate_credits.as_ref().and_then(|c| c.credits()),
            aliases: series_aliases(&d.name, &d.alternative_titles.results, &d.translations),
            provider: self.name().to_string(),
            external_id: d.id.to_string(),
            title: d.name.clone(),
            original_title: d.original_name.clone(),
            original_language: d.original_language.clone(),
            year: year_of(&d.first_air_date),
            first_air_date: d.first_air_date.clone(),
            status: d.status.clone(),
            overview: d.overview.clone(),
            tagline: d.tagline.clone(),
            homepage: d.homepage.clone(),
            adult: d.adult,
            content_rating: self.tv_certification(&d),
            ratings: vec![Rating {
                source: "tmdb".to_string(),
                value: d.vote_average,
                votes: d.vote_count,
            }],
            genres: names(&d.genres),
            keywords: names(&d.keywords.results),
            production_companies: names(&d.production_companies),
            production_countries: names(&d.production_countries),
            networks: names(&d.networks),
            raw: body,
            ..SeriesInfo::default()
        };
        for language in &d.spoken_languages {
            if !language.english_name.is_empty() {
                info.spoken_languages.push(language.english_name.clone());
            }
        }
        for season in &d.seasons {
            info.seasons.push(SeasonInfo {
                number: season.season_number,
                title: season.name.clone(),
                overview: season.overview.clone(),
                air_date: season.air_date.clone(),
                ..SeasonInfo::default()
            });
            let _ = (&season.poster_path, season.episode_count);
        }

        let mut ids = BTreeMap::new();
        if !d.external_ids.imdb_id.is_empty() {
            ids.insert("imdb".to_string(), d.external_ids.imdb_id.clone());
        }
        if let Some(tvdb) = d.external_ids.tvdb_id {
            ids.insert("tvdb".to_string(), tvdb.to_string());
        }
        if !d.external_ids.wikidata_id.is_empty() {
            ids.insert("wikidata".to_string(), d.external_ids.wikidata_id.clone());
        }
        info.other_ids = ids;

        if !d.images.posters.is_empty()
            || !d.images.backdrops.is_empty()
            || !d.images.logos.is_empty()
        {
            let config = self.images().await?;
            info.posters = super::movie::image_refs(
                &d.images.posters,
                &config.base_url,
                &pick_size(&config.poster_sizes, POSTER_SIZE),
                &lang,
                false,
            );
            info.backdrops = super::movie::image_refs(
                &d.images.backdrops,
                &config.base_url,
                &pick_size(&config.backdrop_sizes, BACKDROP_SIZE),
                &lang,
                true,
            );
            info.logos = super::movie::logo_refs(&d.images.logos, &config.base_url, &lang);
        }
        Ok(info)
    }

    /// Picks the content rating for the configured region; empty if none.
    fn tv_certification(&self, d: &TvDetails) -> String {
        for rating in &d.content_ratings.results {
            if rating.iso_3166_1.eq_ignore_ascii_case(self.region()) {
                return rating.rating.trim().to_string();
            }
        }
        String::new()
    }

    /// Fetches one season of a series, including its episodes and images.
    pub async fn season(&self, external_id: &str, season_number: i64) -> Result<SeasonInfo> {
        let parsed = external_id.parse::<u64>().ok().filter(|id| *id != 0);
        if parsed.is_none() || season_number < 0 {
            return Err(Error::not_found(format!(
                "tmdb: invalid season {external_id}/{season_number}: metadata: not found"
            )));
        }
        let path = format!("/tv/{external_id}/season/{season_number}");
        let mut values = BTreeMap::new();
        values.insert("language".to_string(), self.language().to_string());
        values.insert(
            "append_to_response".to_string(),
            "aggregate_credits".to_string(),
        );
        let body = self.get(&path, values).await?;
        let d: TvSeasonDetails = serde_json::from_slice(&body)
            .map_err(|e| Error::Message(format!("tmdb: decode season {path}: {e}")))?;

        let number = if d.season_number == 0 && season_number != 0 {
            season_number
        } else {
            d.season_number
        };
        let mut info = SeasonInfo {
            credits: d.aggregate_credits.as_ref().and_then(|c| c.credits()),
            provider: self.name().to_string(),
            series_id: external_id.to_string(),
            number,
            title: d.name.clone(),
            overview: d.overview.clone(),
            air_date: d.air_date.clone(),
            ..SeasonInfo::default()
        };
        for episode in &d.episodes {
            let mut parsed = EpisodeInfo {
                external_id: episode.id.to_string(),
                season_number: episode.season_number,
                number: episode.episode_number,
                title: episode.name.clone(),
                overview: episode.overview.clone(),
                air_date: episode.air_date.clone(),
                runtime_s: episode.runtime * 60,
                ..EpisodeInfo::default()
            };
            if !episode.still_path.is_empty() {
                parsed.stills = vec![ImageRef {
                    url: episode.still_path.clone(),
                    ..ImageRef::default()
                }];
            }
            info.episodes.push(parsed);
        }

        let need_images =
            !d.poster_path.is_empty() || info.episodes.iter().any(|e| !e.stills.is_empty());
        if need_images {
            let config = self.images().await?;
            let base = config.base_url.trim_end_matches('/').to_string();
            if !d.poster_path.is_empty() {
                info.posters = vec![ImageRef {
                    url: format!(
                        "{base}/{}/{}",
                        pick_size(&config.poster_sizes, POSTER_SIZE),
                        d.poster_path.trim_start_matches('/')
                    ),
                    ..ImageRef::default()
                }];
            }
            let size = pick_size(&config.still_sizes, STILL_SIZE);
            for episode in &mut info.episodes {
                for still in &mut episode.stills {
                    still.url = format!("{base}/{size}/{}", still.url.trim_start_matches('/'));
                }
            }
        }
        Ok(info)
    }
}

/// The series' alternative titles and translations, skipping empty and
/// repeated ones and the title itself.
fn series_aliases(title: &str, alts: &[AltTitle], translations: &Translations) -> Vec<Alias> {
    let views: Vec<super::movie::AltView> = alts
        .iter()
        .map(|alt| super::movie::AltView {
            country: alt.iso_3166_1.clone(),
            title: alt.title.clone(),
            kind: alt.kind.clone(),
        })
        .collect();
    let translated: Vec<(String, String)> = translations
        .translations
        .iter()
        .map(|translation| {
            let mut name = translation.data.title.clone();
            if name.is_empty() {
                name = translation.data.name.clone();
            }
            (translation.iso_639_1.clone(), name)
        })
        .collect();
    super::movie::aliases_from_views(title, &views, &translated)
}

fn names(items: &[NamedItem]) -> Vec<String> {
    items
        .iter()
        .filter(|item| !item.name.is_empty())
        .map(|item| item.name.clone())
        .collect()
}
