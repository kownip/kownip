//! TVDB v4. Two roles: a guide provider (a series' seasons and episodes in
//! aired order, the numbering libraries and release groups use; TMDB files a
//! multi-cour show as one long season), and a full metadata provider
//! ([`provider`]) for people who pick TVDB, or Hybrid, as their metadata
//! server.

mod lang;
mod provider;
mod wire;

use std::sync::Arc;

use serde::Deserialize;

use super::{Error, GuideProvider, Result};
use crate::catalog::{GuideEpisode, GuideSeason};
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Duration;

/// The default base URL.
pub const DEFAULT_BASE_URL: &str = "https://api4.thetvdb.com/v4";
/// The most pages read for one series (500 episodes each).
const MAX_PAGES: usize = 20;

/// What a [`Client`] needs.
#[derive(Default)]
pub struct Config {
    /// The project API key.
    pub api_key: Secret,
    /// The base URL; empty is the real API.
    pub base_url: String,
    /// The language for names and overviews: a BCP 47 tag ("en-US") or TVDB's
    /// own code ("eng"); empty is English.
    pub language: String,
    /// The country whose content ratings are used, ISO 3166-1 alpha-2 ("US").
    pub region: String,
}

/// A TVDB v4 client.
pub struct Client {
    key: std::sync::RwLock<Secret>,
    /// Counts key changes: a token signed in under an older key is not used.
    epoch: std::sync::atomic::AtomicU64,
    base: String,
    /// TVDB's code for the language ("eng").
    language: String,
    /// TVDB's code for the content-rating country ("usa").
    country: String,
    hc: reqwest::Client,
    /// The bearer token and the key epoch it was issued under.
    token: tokio::sync::Mutex<Option<(u64, String)>>,
    /// The last series' episode list, so the seasons of one refresh share a
    /// fetch: TVDB returns every season in one list.
    episodes: std::sync::Mutex<Option<CachedEpisodes>>,
}

/// How long an episode list is reused.
const EPISODES_TTL: std::time::Duration = std::time::Duration::from_secs(120);

struct CachedEpisodes {
    series: String,
    at: std::time::Instant,
    list: Arc<Vec<TvdbEpisode>>,
}

/// The host TVDB serves artwork from; its paths arrive relative.
const ARTWORK_HOST: &str = "https://artworks.thetvdb.com";

/// An absolute artwork URL: TVDB sends some as paths.
fn absolute_image(path: &str) -> String {
    if path.is_empty() || path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else {
        format!("{ARTWORK_HOST}/{}", path.trim_start_matches('/'))
    }
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("tvdb::Client")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct LoginResponse {
    data: LoginData,
}

#[derive(Deserialize)]
struct LoginData {
    token: String,
}

#[derive(Deserialize, Default)]
struct EpisodesResponse {
    #[serde(default)]
    data: EpisodesData,
    #[serde(default)]
    links: Option<Links>,
}

#[derive(Deserialize, Default)]
struct EpisodesData {
    #[serde(default)]
    episodes: Vec<TvdbEpisode>,
}

#[derive(Deserialize, Default)]
struct Links {
    #[serde(default)]
    next: Option<serde_json::Value>,
}

#[derive(Deserialize, Default)]
struct TvdbEpisode {
    #[serde(default, deserialize_with = "wire::loose_string")]
    id: String,
    #[serde(default, deserialize_with = "super::tmdb::null_string")]
    name: String,
    #[serde(default, deserialize_with = "super::tmdb::null_string")]
    overview: String,
    #[serde(default, deserialize_with = "super::tmdb::null_string")]
    aired: String,
    #[serde(default, deserialize_with = "super::tmdb::null_i64")]
    runtime: i64,
    #[serde(
        default,
        rename = "seasonNumber",
        deserialize_with = "super::tmdb::null_i64"
    )]
    season_number: i64,
    #[serde(default, deserialize_with = "super::tmdb::null_string")]
    image: String,
    #[serde(default, deserialize_with = "super::tmdb::null_i64")]
    number: i64,
    #[serde(
        default,
        rename = "absoluteNumber",
        deserialize_with = "super::tmdb::null_i64"
    )]
    absolute_number: i64,
}

impl Client {
    /// A client for `cfg`.
    pub fn new(cfg: Config) -> Result<Client> {
        let hc = reqwest::Client::builder()
            .timeout(Duration(20 * moss_platform::timestamp::SECOND.0).std())
            .build()
            .map_err(|e| Error::message(format!("tvdb: http client: {e}")))?;
        let base = cfg.base_url.trim_end_matches('/').to_string();
        Ok(Client {
            key: std::sync::RwLock::new(cfg.api_key),
            epoch: std::sync::atomic::AtomicU64::new(0),
            base: if base.is_empty() {
                DEFAULT_BASE_URL.to_string()
            } else {
                base
            },
            language: lang::code3(&cfg.language),
            country: lang::country3(&cfg.region),
            hc,
            token: tokio::sync::Mutex::new(None),
            episodes: std::sync::Mutex::new(None),
        })
    }

    /// TVDB's code for the configured language.
    fn language_code(&self) -> String {
        self.language.clone()
    }

    /// TVDB's code for the configured content-rating country.
    fn country_code(&self) -> String {
        self.country.clone()
    }

    /// Every episode of a series, all seasons, in the configured language.
    /// The list is kept for a short while: a refresh asks for each season.
    async fn all_episodes(&self, external_id: &str) -> Result<Arc<Vec<TvdbEpisode>>> {
        if let Some(c) = self.episodes.lock().expect("tvdb: episodes lock").as_ref() {
            if c.series == external_id && c.at.elapsed() < EPISODES_TTL {
                return Ok(c.list.clone());
            }
        }
        let mut episodes: Vec<TvdbEpisode> = Vec::new();
        for page in 0..MAX_PAGES {
            let body = self
                .get(&format!(
                    "/series/{external_id}/episodes/official/{}?page={page}",
                    self.language
                ))
                .await?;
            let parsed: EpisodesResponse = serde_json::from_slice(&body)
                .map_err(|e| Error::message(format!("tvdb: decode episodes: {e}")))?;
            episodes.extend(parsed.data.episodes);
            let more = parsed
                .links
                .and_then(|l| l.next)
                .is_some_and(|n| !n.is_null());
            if !more {
                break;
            }
        }
        let list = Arc::new(episodes);
        *self.episodes.lock().expect("tvdb: episodes lock") = Some(CachedEpisodes {
            series: external_id.to_string(),
            at: std::time::Instant::now(),
            list: list.clone(),
        });
        Ok(list)
    }

    /// Replaces the API key and drops the token signed in under the old one.
    pub fn set_api_key(&self, key: Secret) {
        *self.key.write().expect("tvdb: key lock") = key;
        self.epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.episodes.lock().expect("tvdb: episodes lock") = None;
    }

    /// Whether a key is set.
    pub fn is_configured(&self) -> bool {
        self.key.read().expect("tvdb: key lock").is_set()
    }

    /// Signs in; the token is kept until a request is refused.
    async fn login(&self, key: &Secret) -> Result<String> {
        let body = serde_json::json!({ "apikey": key.reveal() });
        let response = self
            .hc
            .post(format!("{}/login", self.base))
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .map_err(|e| Error::Unavailable(format!("tvdb: login: {}", without_url(&e))))?;
        if !response.status().is_success() {
            return Err(Error::Unavailable(format!(
                "tvdb: login refused ({})",
                response.status()
            )));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|e| Error::message(format!("tvdb: login: {}", without_url(&e))))?;
        let parsed: LoginResponse = serde_json::from_slice(&bytes)
            .map_err(|e| Error::message(format!("tvdb: decode login: {e}")))?;
        Ok(parsed.data.token)
    }

    /// One authenticated GET, signing in again once when the token is refused.
    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        for attempt in 0..2 {
            // The key and its epoch are read together before any sign-in, so
            // a token is only ever kept under the key that earned it.
            let key = self.key.read().expect("tvdb: key lock").clone();
            if !key.is_set() {
                return Err(Error::NotConfigured);
            }
            let epoch = self.epoch.load(std::sync::atomic::Ordering::SeqCst);
            let token = {
                let mut held = self.token.lock().await;
                match held.as_ref() {
                    Some((issued, token)) if *issued == epoch => token.clone(),
                    _ => {
                        let token = self.login(&key).await?;
                        *held = Some((epoch, token.clone()));
                        token
                    }
                }
            };
            let response = self
                .hc
                .get(format!("{}{path}", self.base))
                .bearer_auth(&token)
                .send()
                .await
                .map_err(|e| Error::Unavailable(format!("tvdb: {path}: {}", without_url(&e))))?;
            let status = response.status();
            if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                *self.token.lock().await = None;
                continue;
            }
            if status == reqwest::StatusCode::NOT_FOUND {
                return Err(Error::not_found(format!("tvdb: {path}: not found")));
            }
            if !status.is_success() {
                return Err(Error::Unavailable(format!("tvdb: {path}: {status}")));
            }
            return response
                .bytes()
                .await
                .map(|b| b.to_vec())
                .map_err(|e| Error::Unavailable(format!("tvdb: {path}: {}", without_url(&e))));
        }
        Err(Error::Unavailable("tvdb: sign-in refused".to_string()))
    }
}

/// A reqwest error's text without the URL, which could carry a path of ids.
fn without_url(e: &reqwest::Error) -> String {
    e.to_string()
        .split(" for url")
        .next()
        .unwrap_or_default()
        .to_string()
}

#[async_trait::async_trait]
impl GuideProvider for Client {
    fn name(&self) -> &str {
        "tvdb"
    }

    async fn guide(&self, external_id: &str) -> Result<Vec<GuideSeason>> {
        Ok(group(&self.all_episodes(external_id).await?))
    }
}

/// Groups episodes into seasons, each in episode order.
fn group(episodes: &[TvdbEpisode]) -> Vec<GuideSeason> {
    let mut by_season: std::collections::BTreeMap<i64, Vec<GuideEpisode>> =
        std::collections::BTreeMap::new();
    for e in episodes {
        by_season
            .entry(e.season_number)
            .or_default()
            .push(GuideEpisode {
                number: e.number,
                absolute_number: e.absolute_number,
                title: e.name.clone(),
                overview: e.overview.clone(),
                air_date: e.aired.clone(),
                runtime_s: e.runtime * 60,
                still_url: absolute_image(&e.image),
                ..GuideEpisode::default()
            });
    }
    by_season
        .into_iter()
        .map(|(number, mut episodes)| {
            episodes.sort_by_key(|e| e.number);
            GuideSeason {
                number,
                episode_count: episodes.len() as i64,
                episodes,
                ..GuideSeason::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod client_tests;
#[cfg(test)]
mod provider_tests;

/// A shared handle the metadata service holds.
pub type Shared = Arc<dyn GuideProvider>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_into_aired_order_seasons() {
        let ep = |season: i64, number: i64| TvdbEpisode {
            season_number: season,
            number,
            runtime: 24,
            ..TvdbEpisode::default()
        };
        let seasons = group(&[ep(2, 2), ep(1, 1), ep(2, 1), ep(0, 1)]);
        let shape: Vec<(i64, Vec<i64>)> = seasons
            .iter()
            .map(|s| (s.number, s.episodes.iter().map(|e| e.number).collect()))
            .collect();
        assert_eq!(shape, [(0, vec![1]), (1, vec![1]), (2, vec![1, 2])]);
        assert_eq!(seasons[2].episode_count, 2);
        assert_eq!(seasons[1].episodes[0].runtime_s, 24 * 60);
    }

    #[test]
    fn decodes_nulls_in_an_episode() {
        let body = br#"{"status":"success","data":{"episodes":[
            {"name":null,"overview":null,"aired":null,"runtime":null,"seasonNumber":3,"number":1,"absoluteNumber":null}]},
            "links":{"next":null}}"#;
        let parsed: EpisodesResponse = serde_json::from_slice(body).expect("decode");
        assert_eq!(parsed.data.episodes[0].season_number, 3);
        assert_eq!(parsed.data.episodes[0].runtime, 0);
    }
}
