//! Provider collections of movies: one collection with its members, and the
//! collections of a library. Port of `internal/catalog/collections`.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use super::*;

type R<T> = std::result::Result<T, Failure>;
use crate::platform::api::{self, Failure};
use crate::platform::identity::{self, CurrentUser};
use crate::server::{self, Level};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;
const DEFAULT_MIN_ITEMS: i64 = 2;
const MAX_MIN_ITEMS: i64 = 1000;

/// Serves `/api/v1/collections` and `/api/v1/libraries/{id}/collections`.
pub struct Handler {
    store: Arc<Store>,
    access: Option<Arc<dyn identity::Access>>,
}

impl Handler {
    /// A handler over `store`.
    pub fn new(store: Arc<Store>) -> Handler {
        Handler {
            store,
            access: None,
        }
    }

    /// Registers the collection routes.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        server::routes(mux, Arc::clone(self))
            .add("GET /api/v1/collections/{id}", Level::User, get)
            .add("GET /api/v1/libraries/{id}/collections", Level::User, list)
            .add("GET /api/v1/collections", Level::User, list_all);
    }

    /// Hides collections in libraries the user may not see.
    pub fn with_access(mut self, access: Option<Arc<dyn identity::Access>>) -> Handler {
        self.access = access;
        self
    }

    /// Hides `library_id` from a user who may not see it. The 404 names the
    /// resource the request asked for (`resource`, `id`), not the library.
    async fn guard_library(
        &self,
        user: Option<&identity::User>,
        library_id: &str,
        resource: &'static str,
        id: &str,
    ) -> R<()> {
        let ok = identity::can_see(user, self.access.as_deref(), library_id)
            .await
            .map_err(Failure::Internal)?;
        if !ok {
            return Err(api::not_found(resource, id, format!("no such {resource}")).into());
        }
        Ok(())
    }
}

/// GET `/api/v1/collections/{id}`.
async fn get(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> R<Response> {
    let collection = match h.store.collection_by_id(&id).await {
        Ok(collection) => collection,
        Err(Error::NotFound) => {
            return Err(api::not_found("collection", &id, "no such collection").into())
        }
        Err(e) => return Err(Failure::internal(e)),
    };
    h.guard_library(Some(&user), &collection.library_id, "collection", &id)
        .await?;
    let members = h
        .store
        .collection_members(&collection.id)
        .await
        .map_err(Failure::internal)?;
    let items: Vec<MemberBody> = members
        .iter()
        .map(|m| MemberBody {
            id: m.id.clone(),
            title: m.title.clone(),
            year: if m.year != 0 { Some(m.year) } else { None },
            release_date: optional(&m.release_date),
        })
        .collect();
    Ok(api::write_json(
        StatusCode::OK,
        &DetailBody {
            collection: to_body(&collection),
            items,
        },
    ))
}

/// GET `/api/v1/libraries/{id}/collections`.
async fn list(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(library_id): Path<String>,
    request: Request,
) -> R<Response> {
    match h.store.get_library(&library_id).await {
        Ok(_) => {}
        Err(Error::NotFound) => {
            return Err(api::not_found("library", &library_id, "no such library").into())
        }
        Err(e) => return Err(Failure::internal(e)),
    }
    h.guard_library(Some(&user), &library_id, "library", &library_id)
        .await?;
    let page = parse_page(request.uri().query().unwrap_or(""))?;
    let collections = h
        .store
        .collections_page(
            &library_id,
            page.min_items,
            &page.after_name,
            &page.after_id,
            page.limit + 1,
        )
        .await
        .map_err(Failure::internal)?;
    Ok(write_page(collections, page.limit))
}

/// GET `/api/v1/collections`.
async fn list_all(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> R<Response> {
    let page = parse_page(request.uri().query().unwrap_or(""))?;
    let (all, libraries) = identity::visible_libraries(Some(&user), h.access.as_deref())
        .await
        .map_err(Failure::Internal)?;
    let collections = h
        .store
        .collections_across(
            &libraries,
            all,
            page.min_items,
            &page.after_name,
            &page.after_id,
            page.limit + 1,
        )
        .await
        .map_err(Failure::internal)?;
    Ok(write_page(collections, page.limit))
}

#[derive(Serialize)]
struct CollectionBody {
    id: String,
    library_id: String,
    source: &'static str,
    name: String,
    overview: Option<String>,
    poster_url: Option<String>,
    backdrop_url: Option<String>,
    item_count: i64,
}

#[derive(Serialize)]
struct MemberBody {
    id: String,
    title: String,
    year: Option<i64>,
    release_date: Option<String>,
}

#[derive(Serialize)]
struct DetailBody {
    #[serde(flatten)]
    collection: CollectionBody,
    items: Vec<MemberBody>,
}

#[derive(Serialize)]
struct PageBody {
    items: Vec<CollectionBody>,
    next_cursor: Option<String>,
}

fn optional(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn to_body(collection: &Collection) -> CollectionBody {
    CollectionBody {
        id: collection.id.clone(),
        library_id: collection.library_id.clone(),
        source: "provider",
        name: collection.name.clone(),
        overview: optional(&collection.overview),
        poster_url: optional(&collection.poster_url),
        backdrop_url: optional(&collection.backdrop_url),
        item_count: collection.item_count,
    }
}

struct PageParams {
    limit: i64,
    min_items: i64,
    after_name: String,
    after_id: String,
}

fn parse_page(raw: &str) -> R<PageParams> {
    let mut params = PageParams {
        limit: DEFAULT_LIMIT,
        min_items: DEFAULT_MIN_ITEMS,
        after_name: String::new(),
        after_id: String::new(),
    };
    let mut values: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode(key).ok_or_else(bad_query_string)?;
        let value = decode(value).ok_or_else(bad_query_string)?;
        values.insert(key, value);
    }
    if let Some(raw_limit) = values.get("limit") {
        if !raw_limit.is_empty() {
            match raw_limit.parse::<i64>() {
                Ok(n) if (1..=MAX_LIMIT).contains(&n) => params.limit = n,
                _ => {
                    return Err(api::Invalid::new(
                        "limit",
                        api::Expected::Integer,
                        api::Got::of_integer(raw_limit),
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
    if let Some(raw_min) = values.get("min_items") {
        if !raw_min.is_empty() {
            match raw_min.parse::<i64>() {
                Ok(n) if (1..=MAX_MIN_ITEMS).contains(&n) => params.min_items = n,
                _ => {
                    return Err(api::Invalid::new(
                        "min_items",
                        api::Expected::Integer,
                        api::Got::of_integer(raw_min),
                    )
                    .range(1, MAX_MIN_ITEMS)
                    .error(
                        api::ErrorCode::InvalidMinItems,
                        format!("min_items must be between 1 and {MAX_MIN_ITEMS}"),
                    )
                    .into())
                }
            }
        }
    }
    let (name, id) = decode_cursor(values.get("cursor").map(|s| s.as_str()).unwrap_or(""))?;
    params.after_name = name;
    params.after_id = id;
    Ok(params)
}

fn decode(raw: &str) -> Option<String> {
    percent_encoding::percent_decode_str(&raw.replace('+', " "))
        .decode_utf8()
        .ok()
        .map(|s| s.into_owned())
}

fn bad_query_string() -> Failure {
    api::bad_request(
        api::ErrorCode::InvalidQueryString,
        "the query string is malformed",
    )
    .into()
}

fn write_page(collections: Vec<Collection>, limit: i64) -> Response {
    let mut collections = collections;
    let mut next_cursor = None;
    if collections.len() as i64 > limit {
        collections.truncate(limit as usize);
        if let Some(last) = collections.last() {
            next_cursor = Some(encode_cursor(last));
        }
    }
    let items: Vec<CollectionBody> = collections.iter().map(to_body).collect();
    api::write_json(StatusCode::OK, &PageBody { items, next_cursor })
}

fn encode_cursor(collection: &Collection) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;
    URL_SAFE_NO_PAD.encode(format!("{}\u{0}{}", collection.name, collection.id))
}

fn decode_cursor(raw: &str) -> R<(String, String)> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;
    if raw.is_empty() {
        return Ok((String::new(), String::new()));
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| api::Failure::Api(api::invalid_cursor()))?;
    let text = String::from_utf8(decoded).map_err(|_| api::Failure::Api(api::invalid_cursor()))?;
    match text.split_once('\u{0}') {
        Some((name, id)) => Ok((name.to_string(), id.to_string())),
        None => Err(api::invalid_cursor().into()),
    }
}
