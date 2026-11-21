//! The search endpoints. Port of `internal/catalog/search/http.go`.

use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::Request;
use axum::response::Response;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use http::StatusCode;
use serde::Serialize;

use super::online::Online;
use super::{
    fold, snippet, words, Cursor, Hit, Index, Query, Scope, Segment, KIND_EPISODE, KIND_LIBRARY,
    KIND_MOVIE, KIND_SERIES, TIER_EXACT, TIER_TITLE_PREFIX, TIER_WORD_PREFIX,
};
use crate::catalog::{self, Store, TitleLink, TitleMetadata};
use crate::platform::api::{self, Failure, Query as QueryString};
use crate::platform::identity;
use crate::platform::registry;

/// The page size a request without `limit` gets.
pub const DEFAULT_LIMIT: i64 = 20;
/// The largest accepted `limit`.
pub const MAX_LIMIT: i64 = 50;
/// The longest accepted `q`, in runes.
pub const MAX_QUERY_LEN: usize = 200;

/// The kind of a user setting hit; [`SETTINGS_GROUP`] orders them after every
/// title and library.
pub const KIND_SETTING: &str = "setting";
/// The settings group's place in the ranked order. Port of `settingsGroup`.
pub const SETTINGS_GROUP: i64 = 2;

/// Reads `titles_metadata` rows, for `GET /api/v1/metadata/{id}`.
#[async_trait]
pub trait Titles: Send + Sync {
    /// One stored title; `NotFound` when there is none.
    async fn get_title_metadata(&self, id: &str) -> catalog::Result<TitleMetadata>;
    /// The library items linked to one stored title.
    async fn title_links(&self, id: &str) -> catalog::Result<Vec<TitleLink>>;
}

#[async_trait]
impl Titles for Store {
    async fn get_title_metadata(&self, id: &str) -> catalog::Result<TitleMetadata> {
        Store::get_title_metadata(self, id).await
    }

    async fn title_links(&self, id: &str) -> catalog::Result<Vec<TitleLink>> {
        Store::title_links(self, id).await
    }
}

/// Serves the search endpoints.
pub struct Handler {
    pub(super) index: Arc<Index>,
    pub(super) access: Option<Arc<dyn identity::Access>>,
    pub(super) titles: Option<Arc<dyn Titles>>,
    pub(super) online: Option<Arc<Online>>,
    /// The user settings registry, returned as kind [`KIND_SETTING`].
    pub(super) settings: Vec<registry::Entry>,
    /// The server settings registry; only an administrator's search returns it.
    pub(super) admin_settings: Vec<registry::Entry>,
}

impl std::fmt::Debug for Handler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("search::Handler").finish_non_exhaustive()
    }
}

impl Handler {
    /// A handler over `index`.
    pub fn new(index: Arc<Index>) -> Handler {
        Handler {
            index,
            access: None,
            titles: None,
            online: None,
            settings: Vec::new(),
            admin_settings: Vec::new(),
        }
    }

    /// Limits hits to the libraries the signed-in user sees. `None` shows
    /// everything.
    pub fn with_access(self, access: Option<Arc<dyn identity::Access>>) -> Handler {
        Handler { access, ..self }
    }

    /// Serves `GET /api/v1/metadata/{id}` from `titles`.
    pub fn with_titles(self, titles: Arc<dyn Titles>) -> Handler {
        Handler {
            titles: Some(titles),
            ..self
        }
    }

    /// Serves `GET /api/v1/search/online` from `online`.
    pub fn with_online(self, online: Arc<Online>) -> Handler {
        Handler {
            online: Some(online),
            ..self
        }
    }

    /// Makes the in-app search return entries of the user settings registry as
    /// kind `setting`.
    pub fn with_settings(self, entries: Vec<registry::Entry>) -> Handler {
        Handler {
            settings: entries,
            ..self
        }
    }

    /// Makes the in-app search return entries of the server settings registry
    /// as kind `setting` for an administrator.
    pub fn with_admin_settings(self, entries: Vec<registry::Entry>) -> Handler {
        Handler {
            admin_settings: entries,
            ..self
        }
    }

    /// The index underneath.
    pub fn index(&self) -> &Arc<Index> {
        &self.index
    }

    /// Registers the endpoints.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        let handler = Arc::clone(self);
        crate::server::add(
            mux,
            "GET /api/v1/search",
            crate::server::Level::User,
            move |request| {
                let handler = Arc::clone(&handler);
                async move { api::finish(handler.search(request).await) }
            },
        );
        let handler = Arc::clone(self);
        crate::server::add(
            mux,
            "GET /api/v1/search/areas",
            crate::server::Level::User,
            move |request| {
                let handler = Arc::clone(&handler);
                async move { api::finish(handler.setting_areas(request)) }
            },
        );
        if self.titles.is_some() {
            let handler = Arc::clone(self);
            crate::server::add(
                mux,
                "GET /api/v1/metadata/{id}",
                crate::server::Level::User,
                move |request| {
                    let handler = Arc::clone(&handler);
                    async move { api::finish(handler.get_title(request).await) }
                },
            );
        }
        if self.online.is_some() {
            let handler = Arc::clone(self);
            crate::server::add(
                mux,
                "GET /api/v1/search/online",
                crate::server::Level::User,
                move |request| {
                    let handler = Arc::clone(&handler);
                    async move { api::finish(handler.search_online(request).await) }
                },
            );
        }
    }
}

// --- GET /api/v1/search/areas ------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct AreaKeyJson {
    id: String,
    key: String,
    label: String,
    scope: String,
}

#[derive(Debug, Clone, Serialize)]
struct AreaJson {
    area: String,
    keys: Vec<AreaKeyJson>,
}

#[derive(Debug, Clone, Serialize)]
struct AreasResponse {
    items: Vec<AreaJson>,
}

impl Handler {
    /// The settings areas, and per area the keys the caller may search: the
    /// user preferences, and for an administrator the server settings too.
    fn setting_areas(&self, request: Request) -> Result<Response, Failure> {
        let is_admin = identity::user_from(request.extensions()).is_some_and(|u| u.is_admin);
        let mut entries = self.settings.clone();
        if is_admin {
            entries.extend(self.admin_settings.iter().cloned());
        }
        let items = registry::areas(&entries)
            .into_iter()
            .map(|(area, list)| AreaJson {
                keys: list
                    .into_iter()
                    .map(|e| AreaKeyJson {
                        key: e.name.splitn(4, '.').nth(3).unwrap_or("").to_string(),
                        scope: registry::scope_of(&e.name).to_string(),
                        id: e.name,
                        label: e.label,
                    })
                    .collect(),
                area,
            })
            .collect();
        Ok(api::write_json(StatusCode::OK, &AreasResponse { items }))
    }
}

// --- GET /api/v1/search ------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ParentJson {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HitJson {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub subtitle: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub year: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub season_number: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub episode_number: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub library_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub library_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<ParentJson>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub poster_url: String,
    #[serde(skip_serializing_if = "is_false")]
    pub discovery: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub provider_id: String,
    pub tier: String,
    pub matched: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<Vec<Segment>>,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SearchResponse {
    pub items: Vec<HitJson>,
    pub next_cursor: Option<String>,
}

fn tier_name(tier: i64) -> &'static str {
    match tier {
        TIER_EXACT => "exact",
        TIER_TITLE_PREFIX => "title_prefix",
        TIER_WORD_PREFIX => "word_prefix",
        _ => "other",
    }
}

impl Handler {
    async fn search(&self, request: Request) -> Result<Response, Failure> {
        let values = QueryString::parse(request.uri().query().unwrap_or_default())?;
        let text = values.get("q").unwrap_or_default().to_string();
        if text.trim().is_empty() {
            return Err(
                api::Invalid::new("q", api::Expected::String, api::Got::Missing)
                    .error(api::ErrorCode::InvalidQuery, "q is required")
                    .into(),
            );
        }
        if text.chars().count() > MAX_QUERY_LEN {
            return Err(
                api::Invalid::new("q", api::Expected::String, api::Got::TooLong)
                    .max(MAX_QUERY_LEN)
                    .error(
                        api::ErrorCode::InvalidQuery,
                        format!("q must be at most {MAX_QUERY_LEN} characters"),
                    )
                    .into(),
            );
        }
        let mut limit = DEFAULT_LIMIT;
        if let Some(raw) = values.get("limit") {
            if !raw.is_empty() {
                match raw.parse::<i64>() {
                    Ok(n) if (1..=MAX_LIMIT).contains(&n) => limit = n,
                    _ => {
                        return Err(api::Invalid::new(
                            "limit",
                            api::Expected::Integer,
                            api::Got::of_integer(raw),
                        )
                        .range(1, MAX_LIMIT)
                        .error(
                            api::ErrorCode::InvalidLimit,
                            format!("limit must be between 1 and {MAX_LIMIT}"),
                        )
                        .into())
                    }
                }
            }
        }
        let mut q = Query {
            text: text.clone(),
            limit,
            library_id: values.get("library_id").unwrap_or_default().to_string(),
            ..Query::default()
        };
        if values.has("kind") {
            // Named but possibly all unknown: match nothing rather than
            // everything.
            let mut kinds = Vec::new();
            for value in values.all("kind") {
                for k in value.split(',') {
                    let k = k.trim();
                    if !k.is_empty() {
                        kinds.push(k.to_string());
                    }
                }
            }
            q.kinds = Some(kinds);
        }
        if let Some(raw) = values.get("cursor") {
            if !raw.is_empty() {
                let Some(cursor) = decode_cursor(raw) else {
                    return Err(api::invalid_cursor().into());
                };
                q.after = Some(cursor);
            }
        }
        let user = identity::user_from(request.extensions());
        let (all, libraries) = identity::visible_libraries(user, self.access.as_deref())
            .await
            .map_err(Failure::Internal)?;
        q.scope = Scope { all, libraries };

        let mut out = SearchResponse {
            items: Vec::new(),
            next_cursor: None,
        };
        let mut next: Option<Cursor> = None;
        let in_settings = q.after.as_ref().is_some_and(|c| c.group == SETTINGS_GROUP);
        if !in_settings {
            let page = self.index.search(&q).await.map_err(Failure::internal)?;
            for hit in &page.hits {
                out.items.push(to_hit_json(hit));
            }
            next = page.next;
        }
        // User settings come after every title and library (decision Q20).
        let is_admin = user.is_some_and(|u| u.is_admin);
        if next.is_none() && self.wants_settings(&q, is_admin) {
            let mut after = String::new();
            if in_settings {
                if let Some(cursor) = &q.after {
                    after = cursor.ref_id.clone();
                }
            }
            let (hits, more) =
                self.setting_hits(&text, &after, q.limit - out.items.len() as i64, is_admin);
            let last_id = hits.last().map(|h| h.id.clone()).unwrap_or_default();
            out.items.extend(hits);
            if more && !last_id.is_empty() {
                next = Some(Cursor {
                    group: SETTINGS_GROUP,
                    kind: KIND_SETTING.to_string(),
                    ref_id: last_id,
                    ..Cursor::default()
                });
            } else if more {
                // The titles filled the page: the next page starts the settings.
                next = Some(Cursor {
                    group: SETTINGS_GROUP,
                    kind: KIND_SETTING.to_string(),
                    ref_id: "-".to_string(),
                    ..Cursor::default()
                });
            }
        }
        if let Some(cursor) = &next {
            out.next_cursor = Some(encode_cursor(cursor));
        }
        Ok(api::write_json(StatusCode::OK, &out))
    }

    fn wants_settings(&self, q: &Query, is_admin: bool) -> bool {
        if (self.settings.is_empty() && !(is_admin && !self.admin_settings.is_empty()))
            || !q.library_id.is_empty()
        {
            return false;
        }
        if super::normalize::parse_query(&q.text).has_sxe {
            return false;
        }
        match &q.kinds {
            None => true,
            Some(kinds) => kinds.iter().any(|k| k == KIND_SETTING),
        }
    }

    /// Matches the settings registry (name and label, then description, typos
    /// tolerated) and returns up to `limit` hits after the one named `after`,
    /// and whether more follow.
    fn setting_hits(
        &self,
        text: &str,
        after: &str,
        limit: i64,
        is_admin: bool,
    ) -> (Vec<HitJson>, bool) {
        let mut entries = self.settings.clone();
        if is_admin {
            entries.extend(self.admin_settings.iter().cloned());
        }
        let mut matches = registry::search_scoped(&entries, text);
        if !after.is_empty() {
            if let Some(i) = matches.iter().position(|m| m.entry.name == after) {
                matches.drain(..=i);
            }
        }
        if limit <= 0 {
            let more = !matches.is_empty();
            return (Vec::new(), more);
        }
        let more = matches.len() as i64 > limit;
        if more {
            matches.truncate(limit as usize);
        }
        let mut out = Vec::with_capacity(matches.len());
        for m in &matches {
            let mut hit = HitJson {
                kind: KIND_SETTING.to_string(),
                id: m.entry.name.clone(),
                title: m.entry.label.clone(),
                subtitle: join_non_empty(
                    " · ",
                    &[
                        if registry::scope_of(&m.entry.name) == "admin" {
                            "Server settings"
                        } else {
                            "Settings"
                        },
                        &title_case(&m.entry.page),
                    ],
                ),
                tier: "other".to_string(),
                matched: m.matched.to_string(),
                ..HitJson::default()
            };
            if !m.typo && m.matched != registry::FIELD_DESCRIPTION {
                hit.tier = "word_prefix".to_string();
            }
            if m.matched == registry::FIELD_DESCRIPTION {
                hit.snippet = Some(snippet(&m.entry.description, &words(&fold(text))));
            }
            out.push(hit);
        }
        (out, more)
    }

    // --- GET /api/v1/metadata/{id} ------------------------------------------

    async fn get_title(&self, request: Request) -> Result<Response, Failure> {
        let Some(titles) = &self.titles else {
            return Err(api::no_endpoint().into());
        };
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        let t = match titles.get_title_metadata(&id).await {
            Ok(t) => t,
            Err(catalog::Error::NotFound) => {
                return Err(api::not_found("title", &id, "title not found").into())
            }
            Err(e) => return Err(Failure::internal(e)),
        };
        let links = titles.title_links(&t.id).await.map_err(Failure::internal)?;
        let user = identity::user_from(request.extensions());
        let (all, ids) = identity::visible_libraries(user, self.access.as_deref())
            .await
            .map_err(Failure::Internal)?;
        let visible: std::collections::HashSet<String> = ids.into_iter().collect();
        let mut out = TitleJson {
            id: t.id.clone(),
            kind: t.kind.clone(),
            provider: t.provider.clone(),
            provider_id: t.provider_id.clone(),
            parent_id: t.parent_id.clone(),
            title: t.title.clone(),
            original_title: t.original_title.clone(),
            original_language: t.original_language.clone(),
            year: t.year,
            date: t.date.clone(),
            runtime_s: t.runtime_s,
            status: t.status.clone(),
            overview: t.overview.clone(),
            tagline: t.tagline.clone(),
            content_rating: t.content_rating.clone(),
            genres: t.genres.clone(),
            keywords: t.keywords.clone(),
            production_companies: t.production_companies.clone(),
            networks: t.networks.clone(),
            collection_name: t.collection_name.clone(),
            season_number: t.season_number,
            episode_number: t.episode_number,
            poster_url: t.poster_url.clone(),
            detailed: t.detailed,
            fetched_at: t.fetched_at,
            aliases: Vec::new(),
            library_items: Vec::new(),
        };
        for a in &t.aliases {
            out.aliases.push(AliasJson {
                language: a.language.clone(),
                country: a.country.clone(),
                r#type: a.r#type.clone(),
                text: a.text.clone(),
            });
        }
        for l in &links {
            if all || visible.contains(&l.library_id) {
                out.library_items.push(LinkJson {
                    kind: l.owner_kind.clone(),
                    id: l.owner_id.clone(),
                    library_id: l.library_id.clone(),
                });
            }
        }
        Ok(api::write_json(StatusCode::OK, &out))
    }
}

fn title_case(s: &str) -> String {
    if s.is_empty() {
        return s.to_string();
    }
    // Go slices one byte; a multi-byte first char is not a page name, so the
    // whole string is uppercased rather than splitting it.
    match s.get(0..1) {
        Some(first) => format!("{}{}", first.to_uppercase(), &s[1..]),
        None => s.to_uppercase(),
    }
}

#[derive(Serialize)]
struct AliasJson {
    #[serde(skip_serializing_if = "String::is_empty")]
    language: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    country: String,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    r#type: String,
    text: String,
}

#[derive(Serialize)]
struct LinkJson {
    kind: String,
    id: String,
    library_id: String,
}

/// One stored title, as `GET /api/v1/metadata/{id}` answers it.
struct TitleJson {
    id: String,
    kind: String,
    provider: String,
    provider_id: String,
    parent_id: String,
    title: String,
    original_title: String,
    original_language: String,
    year: i64,
    date: String,
    runtime_s: i64,
    status: String,
    overview: String,
    tagline: String,
    content_rating: String,
    genres: Vec<String>,
    keywords: Vec<String>,
    production_companies: Vec<String>,
    networks: Vec<String>,
    collection_name: String,
    season_number: i64,
    episode_number: i64,
    poster_url: String,
    detailed: bool,
    fetched_at: crate::timestamp::Timestamp,
    aliases: Vec<AliasJson>,
    library_items: Vec<LinkJson>,
}

impl Serialize for TitleJson {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap as _;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("id", &self.id)?;
        map.serialize_entry("kind", &self.kind)?;
        map.serialize_entry("provider", &self.provider)?;
        map.serialize_entry("provider_id", &self.provider_id)?;
        if !self.parent_id.is_empty() {
            map.serialize_entry("parent_id", &self.parent_id)?;
        }
        map.serialize_entry("title", &self.title)?;
        if !self.original_title.is_empty() {
            map.serialize_entry("original_title", &self.original_title)?;
        }
        if !self.original_language.is_empty() {
            map.serialize_entry("original_language", &self.original_language)?;
        }
        if self.year != 0 {
            map.serialize_entry("year", &self.year)?;
        }
        if !self.date.is_empty() {
            map.serialize_entry("date", &self.date)?;
        }
        if self.runtime_s != 0 {
            map.serialize_entry("runtime_s", &self.runtime_s)?;
        }
        if !self.status.is_empty() {
            map.serialize_entry("status", &self.status)?;
        }
        if !self.overview.is_empty() {
            map.serialize_entry("overview", &self.overview)?;
        }
        if !self.tagline.is_empty() {
            map.serialize_entry("tagline", &self.tagline)?;
        }
        if !self.content_rating.is_empty() {
            map.serialize_entry("content_rating", &self.content_rating)?;
        }
        map.serialize_entry("genres", &self.genres)?;
        map.serialize_entry("keywords", &self.keywords)?;
        map.serialize_entry("production_companies", &self.production_companies)?;
        map.serialize_entry("networks", &self.networks)?;
        if !self.collection_name.is_empty() {
            map.serialize_entry("collection_name", &self.collection_name)?;
        }
        if self.season_number != 0 {
            map.serialize_entry("season_number", &self.season_number)?;
        }
        if self.episode_number != 0 {
            map.serialize_entry("episode_number", &self.episode_number)?;
        }
        if !self.poster_url.is_empty() {
            map.serialize_entry("poster_url", &self.poster_url)?;
        }
        map.serialize_entry("detailed", &self.detailed)?;
        map.serialize_entry("fetched_at", &self.fetched_at)?;
        map.serialize_entry("aliases", &self.aliases)?;
        map.serialize_entry("library_items", &self.library_items)?;
        map.end()
    }
}

/// One hit as the API answers it.
pub(crate) fn to_hit_json(h: &Hit) -> HitJson {
    let mut out = HitJson {
        kind: h.kind.clone(),
        id: h.id.clone(),
        title: h.title.clone(),
        year: h.year,
        library_id: h.library_id.clone(),
        library_name: h.library_name.clone(),
        tier: tier_name(h.tier).to_string(),
        matched: h.matched.clone(),
        snippet: h.snippet.clone(),
        ..HitJson::default()
    };
    if h.discovery {
        // No library holds it that the caller can see: say nothing about the
        // server, only what the provider says.
        out.discovery = true;
        out.provider = h.provider.clone();
        out.provider_id = h.provider_id.clone();
        out.poster_url = h.poster_url.clone();
        out.subtitle = join_non_empty(" · ", &[&super::year_text(h.year), "Not in your libraries"]);
        return out;
    }
    let kind = h.kind.as_str();
    if kind == KIND_MOVIE {
        out.subtitle = join_non_empty(" · ", &[&super::year_text(h.year), &h.library_name]);
        if h.poster {
            out.poster_url = format!("/images/movies/{}/poster", h.id);
        }
    } else if kind == KIND_SERIES {
        out.subtitle = join_non_empty(" · ", &[&super::year_text(h.year), &h.library_name]);
        if h.poster {
            out.poster_url = format!("/images/series/{}/poster", h.id);
        }
    } else if kind == KIND_EPISODE {
        out.season_number = h.season;
        out.episode_number = h.episode;
        if out.title.is_empty() {
            // A scanned episode may not have a title until its metadata lands.
            out.title = format!("Episode {}", h.episode);
        }
        out.parent = Some(ParentJson {
            id: h.parent_id.clone(),
            title: h.parent_title.clone(),
        });
        out.subtitle = join_non_empty(
            " · ",
            &[
                &h.parent_title,
                &format!("S{:02}E{:02}", h.season, h.episode),
            ],
        );
        if h.poster {
            out.poster_url = format!("/images/episodes/{}/thumb", h.id);
        } else if h.parent_art {
            out.poster_url = format!("/images/series/{}/poster", h.parent_id);
        }
    } else if kind == KIND_LIBRARY {
        out.subtitle = "Library".to_string();
    }
    out
}

/// Joins the parts that are not empty with `sep`.
pub(crate) fn join_non_empty(sep: &str, parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<&str>>()
        .join(sep)
}

/// The JSON-with-short-keys cursor, base64url-encoded without padding, as Go's
/// `base64.RawURLEncoding` writes it.
pub(crate) fn encode_cursor(cursor: &Cursor) -> String {
    let raw = crate::json::marshal(cursor).unwrap_or_default();
    URL_SAFE_NO_PAD.encode(raw)
}

/// The inverse of [`encode_cursor`]; `None` when the cursor does not decode or
/// is incomplete.
pub(crate) fn decode_cursor(raw: &str) -> Option<Cursor> {
    let decoded = URL_SAFE_NO_PAD.decode(raw).ok()?;
    let cursor: Cursor = serde_json::from_slice(&decoded).ok()?;
    if cursor.kind.is_empty() || cursor.ref_id.is_empty() || !(0..4).contains(&cursor.tier) {
        return None;
    }
    Some(cursor)
}
