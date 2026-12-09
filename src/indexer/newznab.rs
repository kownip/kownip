//! Newznab and Torznab requests: which URL asks an indexer for what. The
//! parameters sent depend on the indexer's caps, so a search uses an id only
//! when the indexer says it can search by it.

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use thiserror::Error;

use super::{Caps, SearchMode};
use crate::platform::secrets::Secret;

/// Characters left as is in a query value (RFC 3986 unreserved).
const VALUE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// The most results moss asks for in one page.
pub const MAX_PAGE: u32 = 100;

/// Where and how to reach one indexer feed.
#[derive(Debug, Clone, PartialEq)]
pub struct Feed {
    /// `https://indexer.example` or a Prowlarr feed such as
    /// `http://prowlarr:9696/1`.
    pub base_url: String,
    /// The API path, `/api` by default.
    pub api_path: String,
    /// The API key; empty for a feed that needs none.
    pub api_key: Secret,
    /// The categories searched; empty searches all.
    pub categories: Vec<u32>,
    /// Extra query text added to every request (`attrs=poster`), without the
    /// leading `&`.
    pub extra_query: Option<String>,
    /// Whether the base URL was on the local network when the indexer was
    /// saved or tested: only then may its fetches reach the local network.
    pub base_local: bool,
}

/// What to ask an indexer.
#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    /// What it supports (`t=caps`).
    Caps,
    /// The newest items, for the feed check (`t=search` with no text).
    Recent,
    /// Free text (`t=search&q=...`).
    Text(String),
    /// A film.
    Movie {
        /// Its title, for a text search when no id can be used.
        title: String,
        /// Its year, added to a text search.
        year: Option<i32>,
        /// `tt0133093`.
        imdb_id: Option<String>,
        /// The TMDB id.
        tmdb_id: Option<u32>,
    },
    /// An episode, a season (no `episode`) or a whole show (neither).
    Episode {
        /// The show's title, for a text search when no id can be used.
        title: String,
        /// The TVDB id.
        tvdb_id: Option<u32>,
        /// The TMDB id.
        tmdb_id: Option<u32>,
        /// `tt0903747`.
        imdb_id: Option<String>,
        /// The season number.
        season: Option<u32>,
        /// The episode number.
        episode: Option<u32>,
        /// The show-wide (absolute) episode number of an anime episode. A
        /// text search sends it (`Title 05`) in place of `S01E05`.
        absolute: Option<u32>,
    },
}

/// A request that cannot be built.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum UrlError {
    /// The base URL is not `http://` or `https://` with a host.
    #[error("indexer: the URL must start with http:// or https:// and name a host")]
    BadBaseUrl,
    /// The indexer supports no way to ask this.
    #[error("indexer: the indexer cannot search this way")]
    Unsupported,
}

/// Checks a base URL: `http` or `https`, a host, no query or fragment.
pub fn check_base_url(url: &str) -> Result<(), UrlError> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or(UrlError::BadBaseUrl)?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || url.contains(['?', '#', ' ']) {
        return Err(UrlError::BadBaseUrl);
    }
    Ok(())
}

/// The URL that asks `feed` for `query`, starting at result `offset`. `caps`
/// is the indexer's last caps answer; it is not read for [`Query::Caps`].
pub fn search_url(
    feed: &Feed,
    caps: &Caps,
    query: &Query,
    offset: u32,
) -> Result<String, UrlError> {
    check_base_url(&feed.base_url)?;
    let mut params: Vec<(&str, String)> = Vec::new();
    match query {
        Query::Caps => params.push(("t", "caps".into())),
        Query::Recent => params.push(("t", "search".into())),
        Query::Text(text) => {
            if !caps.search.supports("q") {
                return Err(UrlError::Unsupported);
            }
            params.push(("t", "search".into()));
            params.push(("q", text.trim().to_string()));
        }
        Query::Movie {
            title,
            year,
            imdb_id,
            tmdb_id,
        } => {
            let text = match year {
                Some(y) => format!("{} {y}", title.trim()),
                None => title.trim().to_string(),
            };
            let mode = &caps.movie_search;
            let mut ids = Vec::new();
            if let Some(id) = imdb_id.as_deref().and_then(imdb_digits) {
                if mode.supports("imdbid") {
                    ids.push(("imdbid", id));
                }
            }
            if let Some(id) = tmdb_id {
                if mode.supports("tmdbid") {
                    ids.push(("tmdbid", id.to_string()));
                }
            }
            if !ids.is_empty() {
                params.push(("t", "movie".into()));
                params.extend(ids);
            } else if mode.supports("q") && !text.is_empty() {
                params.push(("t", "movie".into()));
                params.push(("q", text));
            } else if caps.search.supports("q") && !text.is_empty() {
                params.push(("t", "search".into()));
                params.push(("q", text));
            } else {
                return Err(UrlError::Unsupported);
            }
        }
        Query::Episode {
            title,
            tvdb_id,
            tmdb_id,
            imdb_id,
            season,
            episode,
            absolute,
        } => {
            let mode = &caps.tv_search;
            let mut ids = Vec::new();
            if let Some(id) = tvdb_id {
                if mode.supports("tvdbid") {
                    ids.push(("tvdbid", id.to_string()));
                }
            }
            if let Some(id) = tmdb_id {
                if mode.supports("tmdbid") {
                    ids.push(("tmdbid", id.to_string()));
                }
            }
            if let Some(id) = imdb_id.as_deref().and_then(imdb_digits) {
                if mode.supports("imdbid") {
                    ids.push(("imdbid", id));
                }
            }
            let title = title.trim().to_string();
            if !ids.is_empty() || (mode.supports("q") && !title.is_empty()) {
                params.push(("t", "tvsearch".into()));
                if ids.is_empty() {
                    params.push(("q", title));
                } else {
                    params.extend(ids);
                }
                push_numbers(&mut params, mode, *season, *episode);
            } else if caps.search.supports("q") && !title.is_empty() {
                params.push(("t", "search".into()));
                let numbers = match absolute {
                    Some(n) => format!(" {n:02}"),
                    None => numbers_text(*season, *episode),
                };
                params.push(("q", format!("{title}{numbers}")));
            } else {
                return Err(UrlError::Unsupported);
            }
        }
    }
    if !matches!(query, Query::Caps) {
        if !feed.categories.is_empty() {
            let cats: Vec<String> = feed.categories.iter().map(u32::to_string).collect();
            params.push(("cat", cats.join(",")));
        }
        params.push(("extended", "1".into()));
        let limit = caps.limit_max.unwrap_or(MAX_PAGE).clamp(1, MAX_PAGE);
        params.push(("limit", limit.to_string()));
        if offset > 0 {
            params.push(("offset", offset.to_string()));
        }
    }
    if feed.api_key.is_set() {
        params.push(("apikey", feed.api_key.reveal().to_string()));
    }

    let base = feed.base_url.trim_end_matches('/');
    let path = feed.api_path.trim();
    let path = match path {
        "" => "/api".to_string(),
        p if p.starts_with('/') => p.to_string(),
        p => format!("/{p}"),
    };
    let mut url = format!("{base}{path}?");
    let encoded: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{k}={}", utf8_percent_encode(v, VALUE)))
        .collect();
    url.push_str(&encoded.join("&"));
    if let Some(extra) = feed.extra_query.as_deref() {
        let extra = extra.trim().trim_start_matches(['&', '?']);
        if !extra.is_empty() {
            url.push('&');
            url.push_str(extra);
        }
    }
    Ok(url)
}

fn push_numbers(
    params: &mut Vec<(&str, String)>,
    mode: &SearchMode,
    season: Option<u32>,
    episode: Option<u32>,
) {
    if let Some(s) = season {
        if mode.supports("season") {
            params.push(("season", s.to_string()));
            if let Some(e) = episode {
                if mode.supports("ep") {
                    params.push(("ep", e.to_string()));
                }
            }
        }
    }
}

/// ` S01E02`, ` S01` or nothing, for a text search.
fn numbers_text(season: Option<u32>, episode: Option<u32>) -> String {
    match (season, episode) {
        (Some(s), Some(e)) => format!(" S{s:02}E{e:02}"),
        (Some(s), None) => format!(" S{s:02}"),
        _ => String::new(),
    }
}

/// The digits of an IMDb id, as Newznab wants them (`0133093` from
/// `tt0133093`).
fn imdb_digits(id: &str) -> Option<String> {
    let digits = id.trim().trim_start_matches("tt");
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.to_string())
}
