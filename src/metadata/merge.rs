//! Combining provider results and turning them into catalog writes. Port of
//! `internal/catalog/metadata/merge.go`.

use crate::catalog::{Episode, EpisodeUpdate, Movie, MovieUpdate, Series, SeriesUpdate};

use super::matcher::sort_title;
use super::{EpisodeInfo, MovieInfo, Rating, SeriesInfo};

fn merge_lists(dst: &mut Vec<String>, src: &[String]) {
    if dst.is_empty() {
        dst.extend_from_slice(src);
    }
}

fn merge_string(dst: &mut String, src: &str) {
    if dst.is_empty() {
        *dst = src.to_string();
    }
}

fn merge_number(dst: &mut i64, src: i64) {
    if *dst == 0 {
        *dst = src;
    }
}

fn merge_other_ids(
    dst: &mut std::collections::BTreeMap<String, String>,
    src: &std::collections::BTreeMap<String, String>,
) {
    for (k, v) in src {
        if v.is_empty() {
            continue;
        }
        dst.entry(k.clone()).or_insert_with(|| v.clone());
    }
}

/// Combines movie infos given in provider priority order: the first non-empty
/// value of each field wins, so later providers only fill gaps.
pub fn merge_infos(infos: &[MovieInfo]) -> MovieInfo {
    let mut m = MovieInfo::default();
    for info in infos {
        merge_string(&mut m.title, &info.title);
        merge_string(&mut m.original_title, &info.original_title);
        merge_string(&mut m.original_language, &info.original_language);
        merge_number(&mut m.year, info.year);
        merge_string(&mut m.release_date, &info.release_date);
        merge_string(&mut m.in_cinemas_date, &info.in_cinemas_date);
        merge_string(&mut m.digital_release_date, &info.digital_release_date);
        merge_string(&mut m.physical_release_date, &info.physical_release_date);
        merge_number(&mut m.runtime_s, info.runtime_s);
        merge_string(&mut m.status, &info.status);
        merge_string(&mut m.overview, &info.overview);
        merge_string(&mut m.tagline, &info.tagline);
        merge_string(&mut m.homepage, &info.homepage);
        merge_string(&mut m.content_rating, &info.content_rating);
        merge_string(&mut m.collection_name, &info.collection_name);
        if m.collection.is_none() && info.collection.is_some() {
            m.collection = info.collection.clone();
        }
        m.adult = m.adult || info.adult;
        if m.ratings.is_empty() {
            m.ratings = info.ratings.clone();
        }
        merge_lists(&mut m.genres, &info.genres);
        merge_lists(&mut m.keywords, &info.keywords);
        merge_lists(&mut m.production_companies, &info.production_companies);
        merge_lists(&mut m.production_countries, &info.production_countries);
        merge_lists(&mut m.spoken_languages, &info.spoken_languages);
        m.posters.extend(info.posters.iter().cloned());
        m.backdrops.extend(info.backdrops.iter().cloned());
        m.logos.extend(info.logos.iter().cloned());
        merge_other_ids(&mut m.other_ids, &info.other_ids);
    }
    m
}

/// Combines series infos in provider priority order.
pub fn merge_series_infos(infos: &[SeriesInfo]) -> SeriesInfo {
    let mut m = SeriesInfo::default();
    for info in infos {
        merge_string(&mut m.title, &info.title);
        merge_string(&mut m.original_title, &info.original_title);
        merge_string(&mut m.original_language, &info.original_language);
        merge_number(&mut m.year, info.year);
        merge_string(&mut m.first_air_date, &info.first_air_date);
        merge_string(&mut m.status, &info.status);
        merge_string(&mut m.overview, &info.overview);
        merge_string(&mut m.tagline, &info.tagline);
        merge_string(&mut m.homepage, &info.homepage);
        merge_string(&mut m.content_rating, &info.content_rating);
        m.adult = m.adult || info.adult;
        if m.ratings.is_empty() {
            m.ratings = info.ratings.clone();
        }
        merge_lists(&mut m.genres, &info.genres);
        merge_lists(&mut m.keywords, &info.keywords);
        merge_lists(&mut m.production_companies, &info.production_companies);
        merge_lists(&mut m.production_countries, &info.production_countries);
        merge_lists(&mut m.spoken_languages, &info.spoken_languages);
        merge_lists(&mut m.networks, &info.networks);
        if m.seasons.is_empty() {
            m.seasons = info.seasons.clone();
        }
        m.posters.extend(info.posters.iter().cloned());
        m.backdrops.extend(info.backdrops.iter().cloned());
        m.logos.extend(info.logos.iter().cloned());
        merge_other_ids(&mut m.other_ids, &info.other_ids);
    }
    m
}

/// The ratings JSON column, as Go's `json.Marshal` of `[]rating` writes it.
fn ratings_json(ratings: &[Rating]) -> crate::catalog::Result<String> {
    #[derive(serde::Serialize)]
    struct RatingJson<'a> {
        source: &'a str,
        value: f64,
        votes: i64,
    }
    let rows: Vec<RatingJson<'_>> = ratings
        .iter()
        .map(|r| RatingJson {
            source: &r.source,
            value: r.value,
            votes: r.votes,
        })
        .collect();
    let bytes = crate::json::marshal(&rows)
        .map_err(|e| crate::catalog::Error::Message(format!("metadata: ratings: {e}")))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Turns merged info into the movie write. Title and year fall back to the
/// movie's own so a sparse provider cannot blank them.
pub fn build_update(current: &Movie, m: &MovieInfo) -> crate::catalog::Result<MovieUpdate> {
    let mut u = MovieUpdate {
        title: m.title.clone(),
        original_title: m.original_title.clone(),
        original_language: m.original_language.clone(),
        year: m.year,
        release_date: m.release_date.clone(),
        in_cinemas_date: m.in_cinemas_date.clone(),
        digital_release_date: m.digital_release_date.clone(),
        physical_release_date: m.physical_release_date.clone(),
        runtime_s: m.runtime_s,
        status: m.status.clone(),
        overview: m.overview.clone(),
        tagline: m.tagline.clone(),
        homepage: m.homepage.clone(),
        content_rating: m.content_rating.clone(),
        adult: m.adult,
        genres: m.genres.clone(),
        keywords: m.keywords.clone(),
        production_companies: m.production_companies.clone(),
        production_countries: m.production_countries.clone(),
        spoken_languages: m.spoken_languages.clone(),
        collection_name: m.collection_name.clone(),
        collection: m
            .collection
            .as_ref()
            .map(|c| crate::catalog::CollectionRef {
                provider: c.provider.clone(),
                provider_id: c.provider_id.clone(),
                name: c.name.clone(),
                overview: c.overview.clone(),
            }),
        match_status: crate::catalog::MATCH_MATCHED.to_string(),
        ..MovieUpdate::default()
    };
    if u.title.is_empty() {
        u.title = current.title.clone();
    }
    if u.year == 0 {
        u.year = current.year;
    }
    u.sort_title = sort_title(&u.title);
    if !m.ratings.is_empty() {
        u.ratings = ratings_json(&m.ratings)?;
    }
    Ok(u)
}

/// Turns merged info into the series write.
pub fn build_series_update(
    current: &Series,
    m: &SeriesInfo,
) -> crate::catalog::Result<SeriesUpdate> {
    let mut u = SeriesUpdate {
        title: m.title.clone(),
        original_title: m.original_title.clone(),
        original_language: m.original_language.clone(),
        year: m.year,
        first_air_date: m.first_air_date.clone(),
        status: m.status.clone(),
        overview: m.overview.clone(),
        tagline: m.tagline.clone(),
        homepage: m.homepage.clone(),
        content_rating: m.content_rating.clone(),
        adult: m.adult,
        genres: m.genres.clone(),
        keywords: m.keywords.clone(),
        production_companies: m.production_companies.clone(),
        production_countries: m.production_countries.clone(),
        spoken_languages: m.spoken_languages.clone(),
        networks: m.networks.clone(),
        match_status: crate::catalog::MATCH_MATCHED.to_string(),
        ..SeriesUpdate::default()
    };
    if u.title.is_empty() {
        u.title = current.title.clone();
    }
    if u.year == 0 {
        u.year = current.year;
    }
    u.sort_title = sort_title(&u.title);
    if !m.ratings.is_empty() {
        u.ratings = ratings_json(&m.ratings)?;
    }
    Ok(u)
}

/// Turns provider episode info into the catalog write.
pub fn build_episode_update(current: &Episode, e: &EpisodeInfo) -> EpisodeUpdate {
    let mut u = EpisodeUpdate {
        absolute_number: e.absolute_number,
        title: e.title.clone(),
        overview: e.overview.clone(),
        air_date: e.air_date.clone(),
        runtime_s: e.runtime_s,
        match_status: crate::catalog::MATCH_MATCHED.to_string(),
    };
    if u.title.is_empty() {
        u.title = current.title.clone();
    }
    if u.absolute_number == 0 {
        u.absolute_number = current.absolute_number;
    }
    u
}
