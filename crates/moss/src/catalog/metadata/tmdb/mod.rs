//! A metadata provider backed by The Movie Database (TMDB) API v3. Port of
//! `internal/catalog/metadata/tmdb`.

pub(crate) mod changes;
mod client;
mod collection;
mod credits;
pub mod limiter;
mod movie;
mod tv;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod tmdbstub;

pub use limiter::{Limiter, LimiterConfig, DEFAULT_BURST, DEFAULT_RATE, DEFAULT_TASK_SHARE};

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::gotime::{Duration, Timestamp};
use crate::platform::secrets::Secret;

pub use client::ImageConfig;

/// A TMDB client. Implements [`Provider`](super::Provider),
/// [`SeriesProvider`](super::SeriesProvider),
/// [`ChangesProvider`](super::ChangesProvider) and
/// [`EpisodeCreditsProvider`](super::EpisodeCreditsProvider).
pub struct Client {
    key: Secret,
    base: String,
    hc: reqwest::Client,
    language: String,
    region: String,
    backoff: Duration,
    limiter: Option<std::sync::Arc<Limiter>>,

    cfg: tokio::sync::Mutex<Option<ImageConfig>>,
    overviews: Mutex<BTreeMap<i64, String>>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("tmdb::Client")
            .field("base", &self.base)
            .field("language", &self.language)
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

/// The default base URL.
pub const DEFAULT_BASE_URL: &str = "https://api.themoviedb.org/3";
/// The largest response body moss will read.
pub const MAX_BODY: usize = 10 << 20;
/// The longest Retry-After moss honours.
pub const MAX_RETRY_AFTER: Duration = Duration(10 * crate::gotime::SECOND.0);
/// How many 429s are retried.
pub const MAX_429_RETRIES: i32 = 3;
/// How many 5xx responses are retried.
pub const MAX_5XX_RETRIES: i32 = 2;
/// The base delay between 5xx retries.
pub const DEFAULT_BACKOFF: Duration = Duration(300 * crate::gotime::MILLISECOND.0);
/// The User-Agent moss sends.
pub const USER_AGENT: &str = "moss";
/// The poster size a details call asks for.
pub const POSTER_SIZE: &str = "w780";
/// The backdrop size.
pub const BACKDROP_SIZE: &str = "original";
/// The size used when the wanted one is not advertised.
pub const FALLBACK_IMG_SIZE: &str = "original";
/// The poster size of a search result: a list thumbnail.
pub const SEARCH_POSTER_SIZE: &str = "w185";
/// The still size a season asks for.
pub const STILL_SIZE: &str = "w300";

/// Configures a [`Client`].
#[derive(Default)]
pub struct Config {
    /// A v3 API key or v4 read access token; unset means not configured.
    pub api_key: Secret,
    /// The base URL; tests point it at a local server.
    pub base_url: String,
    /// The HTTP client; default 15 s timeout.
    pub http_client: Option<reqwest::Client>,
    /// Default `en-US`.
    pub language: String,
    /// ISO 3166-1, default `US`; used to pick the certification.
    pub region: String,
    /// Holds requests back to the configured rate.
    pub limiter: Option<std::sync::Arc<Limiter>>,
}

impl Client {
    /// Applies defaults to `cfg` and returns a client.
    pub fn new(cfg: Config) -> crate::catalog::metadata::Result<Client> {
        let base = cfg.base_url.trim_end_matches('/').to_string();
        let hc = match cfg.http_client {
            Some(hc) => hc,
            None => reqwest::Client::builder()
                .timeout(Duration(15 * crate::gotime::SECOND.0).std())
                .build()
                .map_err(|e| {
                    crate::catalog::metadata::Error::message(format!("tmdb: http client: {e}"))
                })?,
        };
        Ok(Client {
            key: cfg.api_key,
            base: if base.is_empty() {
                DEFAULT_BASE_URL.to_string()
            } else {
                base
            },
            hc,
            language: if cfg.language.is_empty() {
                "en-US".to_string()
            } else {
                cfg.language
            },
            region: if cfg.region.is_empty() {
                "US".to_string()
            } else {
                cfg.region
            },
            backoff: DEFAULT_BACKOFF,
            limiter: cfg.limiter,
            cfg: tokio::sync::Mutex::new(None),
            overviews: Mutex::new(BTreeMap::new()),
        })
    }

    /// The client's name in external ids and provider data: `tmdb`.
    pub fn name(&self) -> &'static str {
        "tmdb"
    }

    /// Sets the base delay between 5xx retries, as the tests do.
    pub fn set_backoff(&mut self, backoff: Duration) {
        self.backoff = backoff;
    }

    /// The language a request asks for.
    pub fn language(&self) -> &str {
        &self.language
    }

    /// The region a certification is picked for.
    pub fn region(&self) -> &str {
        &self.region
    }
}

/// The TMDB client with a fixed base URL, for the tests and the stub.
pub fn new_client(api_key: &str, base_url: &str) -> crate::catalog::metadata::Result<Client> {
    Client::new(Config {
        api_key: Secret::new(api_key),
        base_url: base_url.to_string(),
        ..Config::default()
    })
}

/// Decodes a string field that TMDB may send as `null`, as Go's decoder leaves
/// a string untouched for `null`.
pub(crate) fn null_string<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

/// A timestamp in the shape the changes endpoints take: `YYYY-MM-DD` in UTC.
pub(crate) fn date_only(time: Timestamp) -> String {
    let days = time.0.div_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's days-to-civil conversion, as Go's `time.Date` prints it.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

// --- the provider traits -------------------------------------------------

#[async_trait::async_trait]
impl super::Provider for Client {
    fn name(&self) -> &str {
        "tmdb"
    }

    async fn search_movie(
        &self,
        q: &super::Query,
    ) -> crate::catalog::metadata::Result<Vec<super::Candidate>> {
        Client::search_movie(self, q).await
    }

    async fn movie(&self, external_id: &str) -> crate::catalog::metadata::Result<super::MovieInfo> {
        Client::movie(self, external_id).await
    }

    fn as_series(&self) -> Option<&dyn super::SeriesProvider> {
        Some(self)
    }

    fn as_changes(&self) -> Option<&dyn super::ChangesProvider> {
        Some(self)
    }

    fn as_poster_resolver(&self) -> Option<&dyn super::PosterResolver> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl super::SeriesProvider for Client {
    async fn search_series(
        &self,
        q: &super::Query,
    ) -> crate::catalog::metadata::Result<Vec<super::Candidate>> {
        Client::search_series(self, q).await
    }

    async fn series(
        &self,
        external_id: &str,
    ) -> crate::catalog::metadata::Result<super::SeriesInfo> {
        Client::series(self, external_id).await
    }

    async fn season(
        &self,
        external_id: &str,
        season_number: i64,
    ) -> crate::catalog::metadata::Result<super::SeasonInfo> {
        Client::season(self, external_id, season_number).await
    }

    fn as_episode_credits(&self) -> Option<&dyn super::EpisodeCreditsProvider> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl super::EpisodeCreditsProvider for Client {
    async fn episode_credits(
        &self,
        series_id: &str,
        season: i64,
        episode: i64,
    ) -> crate::catalog::metadata::Result<Vec<crate::catalog::Credit>> {
        Client::episode_credits(self, series_id, season, episode).await
    }
}

#[async_trait::async_trait]
impl super::ChangesProvider for Client {
    fn name(&self) -> &str {
        "tmdb"
    }

    fn changes_window(&self) -> Duration {
        changes::CHANGES_WINDOW
    }

    async fn movie_changes(
        &self,
        since: Timestamp,
        until: Timestamp,
    ) -> crate::catalog::metadata::Result<Vec<String>> {
        self.changes("/movie/changes", since, until).await
    }

    async fn series_changes(
        &self,
        since: Timestamp,
        until: Timestamp,
    ) -> crate::catalog::metadata::Result<Vec<String>> {
        self.changes("/tv/changes", since, until).await
    }
}
