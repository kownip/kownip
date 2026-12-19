//! The quality settings API: the fixed quality list with each quality's size
//! limits, and the quality profiles.
//!
//! Routes (all administrator only):
//! - `GET /api/v1/admin/qualities`: the list, with limits in effect.
//! - `PUT /api/v1/admin/qualities/{key}`: set a quality's size limits.
//! - `DELETE /api/v1/admin/qualities/{key}`: return it to the built-in limits.
//! - `PUT /api/v1/admin/qualities/{key}/title`: set its title (for file
//!   naming). An empty title, or one equal to the name, clears it.
//! - `GET`, `POST /api/v1/admin/quality-profiles`; `GET`, `PUT`, `DELETE
//!   /api/v1/admin/quality-profiles/{id}`.
//! - Custom formats and the release test route: see [`formats`].
//! - Export and import as files, and the presets: see [`transfer`].

mod formats;
mod transfer;

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use moss_acquisition::quality::{Error, Store, StoredProfile};
use moss_acquisition::rulefile::presets::{self, OriginView};
use moss_acquisition::rulefile::MAX_TITLE;
use moss_platform::api::{self, Failure, Level};
use moss_platform::timestamp::Timestamp;
use moss_release::{Profile, Quality, SizeLimits};

/// The `reason` of a format that no room is left for beside the stored ones.
const NO_ROOM: &str = "no_room";

/// One quality as the list route shows it.
#[derive(Debug, Serialize)]
struct QualityBody {
    key: &'static str,
    name: &'static str,
    /// The title in effect: the one the administrator set, or the name.
    title: String,
    limits: SizeLimits,
    defaults: SizeLimits,
    customized: bool,
}

/// The body of `PUT /qualities/{key}/title`.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TitleBody {
    title: String,
}

/// A profile as the routes show it: its id, then the profile's own fields.
#[derive(Debug, Serialize)]
struct ProfileBody<'a> {
    id: &'a str,
    #[serde(flatten)]
    profile: &'a Profile,
    origin: Option<OriginView>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl<'a> ProfileBody<'a> {
    async fn of(stored: &'a StoredProfile) -> ProfileBody<'a> {
        // The guide is read only when something came from it.
        let origin = match stored.origin {
            Some(_) => presets::guide().await.origin_of_profile(stored),
            None => None,
        };
        ProfileBody {
            id: &stored.id,
            profile: &stored.profile,
            origin,
            created_at: stored.created_at,
            updated_at: stored.updated_at,
        }
    }
}

async fn profile_response(status: StatusCode, stored: &StoredProfile) -> Response {
    api::write_json(status, &ProfileBody::of(stored).await)
}

/// Turns a store error into its API error. A `NotFound` here is a store
/// call that should not miss, so it is internal; lookups by id go through
/// [`lookup_error`].
fn map_error(error: Error) -> Failure {
    match error {
        Error::FormatNameTaken => api::conflict(
            crate::codes::FORMAT_NAME_TAKEN,
            "another custom format already has that name",
        )
        .with_details(serde_json::json!({ "field": "name" }))
        .into(),
        Error::NameTaken => api::conflict(
            crate::codes::PROFILE_NAME_TAKEN,
            "another profile already has that name",
        )
        .with_details(serde_json::json!({ "field": "name" }))
        .into(),
        Error::InUse(usage) => api::conflict(
            crate::codes::PROFILE_IN_USE,
            "the profile is in use; name a replacement profile to delete it",
        )
        .with_details(serde_json::json!(usage))
        .into(),
        Error::UnknownFormat(id) => formats::unknown_format(&id),
        Error::Invalid(e) => formats::invalid_format(&e, None),
        Error::TooMuch(limit) => api::bad_request(crate::codes::INVALID_FORMAT, limit.text())
            .with_details(serde_json::json!({ "reason": NO_ROOM, "condition": null }))
            .into(),
        Error::FormatNotNameable => api::conflict(
            crate::codes::FORMAT_IN_NAMING,
            "a naming pattern names this custom format, and a pattern cannot hold the new name: use only letters, digits, spaces, + and -",
        )
        .with_details(serde_json::json!({ "field": "name" }))
        .into(),
        Error::FormatInNaming(fields) => api::conflict(
            crate::codes::FORMAT_IN_NAMING,
            "a naming pattern names this custom format; take it out of the pattern first",
        )
        .with_details(serde_json::json!({ "patterns": fields }))
        .into(),
        Error::BadReplacement => api::bad_request(
            crate::codes::INVALID_REPLACEMENT,
            "the replacement must be another profile that exists",
        )
        .with_details(serde_json::json!({ "field": "replacement" }))
        .into(),
        other => Failure::internal(other),
    }
}

/// [`map_error`] for a lookup of `resource` `id`: a miss is a 404 that
/// names it.
fn lookup_error<'a>(resource: &'static str, id: &'a str) -> impl FnOnce(Error) -> Failure + 'a {
    move |error| match error {
        Error::NotFound => api::not_found(resource, id, format!("{resource} not found")).into(),
        other => map_error(other),
    }
}

/// Serves the quality routes.
pub struct Handler {
    store: Store,
    library_only: bool,
}

impl Handler {
    /// A handler over `store`.
    pub fn new(store: Store) -> Handler {
        Handler {
            store,
            library_only: false,
        }
    }

    /// Serves only what names the library's files: the quality list and the
    /// titles. Not limits, profiles and custom formats.
    pub fn library_only(mut self) -> Handler {
        self.library_only = true;
        self
    }

    /// Registers the routes on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let library_only = self.library_only;
        let mut routes = api::routes(mux, Arc::new(self));
        routes
            .add("GET /api/v1/admin/qualities", Level::Admin, list_qualities)
            .add(
                "PUT /api/v1/admin/qualities/{key}/title",
                Level::Admin,
                put_title,
            );
        if library_only {
            return;
        }
        routes
            .add(
                "PUT /api/v1/admin/qualities/{key}",
                Level::Admin,
                put_limits,
            )
            .add(
                "DELETE /api/v1/admin/qualities/{key}",
                Level::Admin,
                reset_limits,
            )
            .add(
                "GET /api/v1/admin/quality-profiles",
                Level::Admin,
                list_profiles,
            )
            .add(
                "POST /api/v1/admin/quality-profiles",
                Level::Admin,
                create_profile,
            )
            .add(
                "GET /api/v1/admin/quality-profiles/{id}",
                Level::Admin,
                get_profile,
            )
            .add(
                "PUT /api/v1/admin/quality-profiles/{id}",
                Level::Admin,
                put_profile,
            )
            .add(
                "DELETE /api/v1/admin/quality-profiles/{id}",
                Level::Admin,
                delete_profile,
            )
            .add(
                "GET /api/v1/admin/quality-profiles/{id}/usage",
                Level::Admin,
                profile_usage,
            )
            .add(
                "GET /api/v1/admin/custom-formats",
                Level::Admin,
                formats::list_formats,
            )
            .add(
                "POST /api/v1/admin/custom-formats",
                Level::Admin,
                formats::create_format,
            )
            .add(
                "GET /api/v1/admin/custom-formats/{id}",
                Level::Admin,
                formats::get_format,
            )
            .add(
                "PUT /api/v1/admin/custom-formats/{id}",
                Level::Admin,
                formats::put_format,
            )
            .add(
                "DELETE /api/v1/admin/custom-formats/{id}",
                Level::Admin,
                formats::delete_format,
            )
            .add(
                "POST /api/v1/admin/custom-format-tests",
                Level::Admin,
                formats::test_release,
            )
            .add(
                "GET /api/v1/admin/rule-files/{kind}",
                Level::Admin,
                transfer::export,
            )
            .add(
                "POST /api/v1/admin/rule-file-readings",
                Level::Admin,
                transfer::read,
            )
            .add(
                "POST /api/v1/admin/rule-file-imports",
                Level::Admin,
                transfer::import,
            )
            .add(
                "GET /api/v1/admin/rule-presets",
                Level::Admin,
                transfer::presets,
            )
            .add(
                "GET /api/v1/admin/rule-presets/{id}",
                Level::Admin,
                transfer::preset,
            );
    }

    /// One quality as the list route shows it, read from the store.
    async fn quality_body(&self, quality: Quality) -> Result<QualityBody, Failure> {
        let overrides = self.store.size_overrides().await.map_err(map_error)?;
        let titles = self.store.titles().await.map_err(map_error)?;
        Ok(QualityBody {
            key: quality.key(),
            name: quality.name(),
            title: titles
                .get(&quality)
                .cloned()
                .unwrap_or_else(|| quality.name().into()),
            limits: overrides
                .get(&quality)
                .copied()
                .unwrap_or_else(|| quality.default_limits()),
            defaults: quality.default_limits(),
            customized: overrides.contains_key(&quality),
        })
    }
}

async fn list_qualities(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let overrides = h.store.size_overrides().await.map_err(map_error)?;
    let titles = h.store.titles().await.map_err(map_error)?;
    let items: Vec<QualityBody> = Quality::all()
        .map(|q| QualityBody {
            key: q.key(),
            name: q.name(),
            title: titles.get(&q).cloned().unwrap_or_else(|| q.name().into()),
            limits: overrides
                .get(&q)
                .copied()
                .unwrap_or_else(|| q.default_limits()),
            defaults: q.default_limits(),
            customized: overrides.contains_key(&q),
        })
        .collect();
    Ok(api::write_json(
        StatusCode::OK,
        &serde_json::json!({ "items": items }),
    ))
}

async fn put_limits(
    State(h): State<Arc<Handler>>,
    Path(key): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let quality = quality_of(&key)?;
    let limits: SizeLimits = api::decode_json(request).await?;
    check_limits(&limits, None)?;
    h.store
        .set_limits(quality, &limits)
        .await
        .map_err(map_error)?;
    Ok(api::write_json(
        StatusCode::OK,
        &h.quality_body(quality).await?,
    ))
}

async fn reset_limits(
    State(h): State<Arc<Handler>>,
    Path(key): Path<String>,
) -> Result<Response, Failure> {
    let quality = quality_of(&key)?;
    h.store.reset_limits(quality).await.map_err(map_error)?;
    Ok(no_content())
}

async fn put_title(
    State(h): State<Arc<Handler>>,
    Path(key): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let quality = quality_of(&key)?;
    let body: TitleBody = api::decode_json(request).await?;
    let title = body.title.trim();
    check_title(title)?;
    h.store.set_title(quality, title).await.map_err(map_error)?;
    Ok(api::write_json(
        StatusCode::OK,
        &h.quality_body(quality).await?,
    ))
}

async fn list_profiles(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let stored = h.store.list_profiles().await.map_err(map_error)?;
    let mut items: Vec<ProfileBody> = Vec::with_capacity(stored.len());
    for profile in &stored {
        items.push(ProfileBody::of(profile).await);
    }
    Ok(api::write_json(
        StatusCode::OK,
        &serde_json::json!({ "items": items }),
    ))
}

async fn create_profile(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let profile = read_profile(request).await?;
    let id = moss_catalog::new_id();
    let stored = h
        .store
        .create_profile(&id, &profile, Timestamp::now())
        .await
        .map_err(map_error)?;
    Ok(profile_response(StatusCode::CREATED, &stored).await)
}

async fn get_profile(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let stored = h
        .store
        .get_profile(&id)
        .await
        .map_err(lookup_error("profile", &id))?;
    Ok(profile_response(StatusCode::OK, &stored).await)
}

async fn put_profile(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let profile = read_profile(request).await?;
    let stored = h
        .store
        .update_profile(&id, &profile, Timestamp::now())
        .await
        .map_err(lookup_error("profile", &id))?;
    Ok(profile_response(StatusCode::OK, &stored).await)
}

async fn delete_profile(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let query = api::Query::parse(request.uri().query().unwrap_or_default())?;
    let replacement = query
        .get("replacement")
        .map(str::trim)
        .filter(|r| !r.is_empty());
    h.store
        .delete_profile(&id, replacement)
        .await
        .map_err(lookup_error("profile", &id))?;
    Ok(no_content())
}

async fn profile_usage(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let usage = h
        .store
        .profile_usage(&id)
        .await
        .map_err(lookup_error("profile", &id))?;
    Ok(api::write_json(StatusCode::OK, &usage))
}

fn no_content() -> Response {
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    response
}

fn quality_of(key: &str) -> Result<Quality, Failure> {
    Quality::from_key(key).ok_or_else(|| api::not_found("quality", key, "no such quality").into())
}

/// Reads and checks a profile from the body. A profile that breaks a rule is
/// a 400 `invalid_profile` whose `details.reason` is the stable reason code.
async fn read_profile(request: Request) -> Result<Profile, Failure> {
    let profile: Profile = api::decode_json(request).await?;
    check_profile(&profile, None)?;
    Ok(profile)
}

/// [`read_profile`]'s check. `name` is the profile at fault, for a request
/// that holds several.
fn check_profile(profile: &Profile, name: Option<&str>) -> Result<(), Failure> {
    profile.validate().map_err(|e| {
        let mut details = serde_json::json!({ "reason": e.code() });
        if let Some(quality) = e.quality() {
            details["quality"] = quality.key().into();
        }
        if let Some(name) = name {
            details["name"] = name.into();
        }
        api::bad_request(moss_playback::codes::INVALID_PROFILE, e.to_string())
            .with_details(details)
            .into()
    })
}

/// `quality` is the one at fault, for a request that holds several.
fn check_limits(limits: &SizeLimits, quality: Option<Quality>) -> Result<(), Failure> {
    limits.validate().map_err(|e| {
        let text = match quality {
            Some(quality) => format!("{quality}: {}", e.text()),
            None => e.text().to_string(),
        };
        api::Invalid::new("limits", api::Expected::Object, api::Got::Invalid)
            .error(crate::codes::INVALID_SIZE_LIMITS, text)
            .into()
    })
}

fn check_title(title: &str) -> Result<(), Failure> {
    if title.chars().count() > MAX_TITLE {
        return Err(
            api::Invalid::new("title", api::Expected::String, api::Got::TooLong)
                .max(MAX_TITLE)
                .error(
                    crate::codes::INVALID_TITLE,
                    "a quality title has at most 100 characters",
                )
                .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
