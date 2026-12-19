//! The custom format routes (all administrator only):
//! - `GET`, `POST /api/v1/admin/custom-formats`; `GET`, `PUT`, `DELETE
//!   /api/v1/admin/custom-formats/{id}`.
//! - `POST /api/v1/admin/custom-format-tests`: parse a release name and say
//!   which formats match it and what each profile scores it.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{lookup_error, map_error, no_content, Handler};
use moss_acquisition::quality::{blocking, scoring, StoredFormat};
use moss_acquisition::rulefile::presets::{self, OriginView};
use moss_platform::api::{self, Failure};
use moss_platform::timestamp::Timestamp;
use moss_release::{
    languages_of, parse, Candidate, Compiled, CustomFormat, FormatError, ReleaseType, LANGUAGES,
};

/// The longest release name the test route reads, in bytes.
const MAX_NAME: usize = 1000;

/// A format as the routes show it: its id, then its own fields.
#[derive(Debug, Serialize)]
pub(super) struct FormatBody<'a> {
    id: &'a str,
    #[serde(flatten)]
    format: &'a CustomFormat,
    origin: Option<OriginView>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl<'a> FormatBody<'a> {
    async fn of(stored: &'a StoredFormat) -> FormatBody<'a> {
        // The guide is read only when something came from it.
        let origin = match stored.origin {
            Some(_) => presets::guide().await.origin_of_format(stored),
            None => None,
        };
        FormatBody {
            id: &stored.id,
            format: &stored.format,
            origin,
            created_at: stored.created_at,
            updated_at: stored.updated_at,
        }
    }
}

/// A format that breaks a rule is a 400 `invalid_format` whose `details` hold
/// the stable reason code and, for a condition, its 0-based index. `name` is
/// the format at fault, for a request that holds several.
pub(super) fn invalid_format(error: &FormatError, name: Option<&str>) -> Failure {
    let mut details = serde_json::json!({
        "reason": error.code(),
        "condition": error.index(),
    });
    if let Some(name) = name {
        details["name"] = name.into();
    }
    api::bad_request(crate::codes::INVALID_FORMAT, error.to_string())
        .with_details(details)
        .into()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TestInput {
    /// The release name.
    name: String,
    /// The size of the release, when known.
    #[serde(default)]
    size_bytes: Option<u64>,
    /// Flags the indexer set.
    #[serde(default)]
    flags: Vec<String>,
    /// A format not yet saved, to test along with the stored ones.
    #[serde(default)]
    format: Option<CustomFormat>,
    /// The original language of the title, when known.
    #[serde(default)]
    original_language: Option<String>,
}

pub(super) async fn list_formats(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let stored = h.store.list_formats().await.map_err(map_error)?;
    let mut items: Vec<FormatBody> = Vec::with_capacity(stored.len());
    for format in &stored {
        items.push(FormatBody::of(format).await);
    }
    Ok(api::write_json(
        StatusCode::OK,
        &serde_json::json!({ "items": items }),
    ))
}

pub(super) async fn create_format(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let format: CustomFormat = api::decode_json(request).await?;
    let id = moss_catalog::new_id();
    let stored = h
        .store
        .create_format(&id, &format, Timestamp::now())
        .await
        .map_err(map_error)?;
    Ok(api::write_json(
        StatusCode::CREATED,
        &FormatBody::of(&stored).await,
    ))
}

pub(super) async fn get_format(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let stored = h
        .store
        .get_format(&id)
        .await
        .map_err(lookup_error("format", &id))?;
    Ok(api::write_json(
        StatusCode::OK,
        &FormatBody::of(&stored).await,
    ))
}

pub(super) async fn put_format(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let format: CustomFormat = api::decode_json(request).await?;
    let stored = h
        .store
        .update_format(&id, &format, Timestamp::now())
        .await
        .map_err(lookup_error("format", &id))?;
    Ok(api::write_json(
        StatusCode::OK,
        &FormatBody::of(&stored).await,
    ))
}

pub(super) async fn delete_format(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    h.store
        .delete_format(&id, Timestamp::now())
        .await
        .map_err(lookup_error("format", &id))?;
    Ok(no_content())
}

pub(super) async fn test_release(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let input: TestInput = api::decode_json(request).await?;
    if input.name.trim().is_empty() || input.name.len() > MAX_NAME {
        let got = if input.name.trim().is_empty() {
            api::Got::Missing
        } else {
            api::Got::TooLong
        };
        return Err(api::Invalid::new("name", api::Expected::String, got)
            .range(1, MAX_NAME)
            .error(
                crate::codes::INVALID_RELEASE_NAME,
                format!("The release name needs 1 to {MAX_NAME} bytes."),
            )
            .into());
    }
    let original = match &input.original_language {
        None => None,
        Some(sent) => Some(
            *LANGUAGES
                .iter()
                .find(|l| l.eq_ignore_ascii_case(sent.trim()))
                .ok_or_else(|| {
                    api::Invalid::new("original_language", api::Expected::OneOf, api::Got::Unknown)
                        .allowed(LANGUAGES.iter().copied())
                        .error(
                            moss_acquisition::codes::INVALID_REQUEST,
                            "original_language is not a language that kownip knows",
                        )
                })?,
        ),
    };
    let draft = match input.format {
        None => None,
        Some(draft) => Some(
            blocking(move || Compiled::new(&draft))
                .await
                .map_err(|e| invalid_format(&e, None))?,
        ),
    };
    let formats = h.store.formats().await.map_err(map_error)?;
    let profiles = h.store.list_profiles().await.map_err(map_error)?;
    let set = formats.compiled.for_title(original);
    let (name, size_bytes, flags) = (input.name, input.size_bytes, input.flags);
    let (parsed, languages, matched, draft_matches) = scoring(move || {
        let parsed = parse(&name);
        let candidate = Candidate {
            size_bytes,
            flags: &flags,
            ..Candidate::named(&name, &parsed)
        };
        let languages: Vec<String> = languages_of(&candidate, original)
            .into_iter()
            .map(str::to_string)
            .collect();
        let matched: Vec<String> = set
            .matching(&candidate)
            .into_iter()
            .map(str::to_string)
            .collect();
        let draft_matches = draft.map(|c| c.matches(&candidate, original));
        (parsed, languages, matched, draft_matches)
    })
    .await;
    let matched: Vec<&str> = matched.iter().map(String::as_str).collect();

    let matches: Vec<_> = formats
        .stored
        .iter()
        .filter(|f| matched.contains(&f.id.as_str()))
        .map(|f| serde_json::json!({ "id": f.id, "name": f.format.name }))
        .collect();
    let scores: Vec<_> = profiles
        .iter()
        .map(|p| {
            let score = p.profile.format_score(&matched);
            serde_json::json!({
                "profile_id": p.id,
                "profile_name": p.profile.name,
                "score": score,
                "allowed": p.profile.score_allows(score),
            })
        })
        .collect();
    Ok(api::write_json(
        StatusCode::OK,
        &serde_json::json!({
            "parsed": {
                "title": parsed.title,
                "year": parsed.year,
                "quality": parsed.quality.key(),
                "source": parsed.source.key(),
                "resolution": parsed.resolution,
                "modifier": parsed.modifier.key(),
                "group": parsed.group,
                "edition": parsed.edition,
                "languages": languages,
                "release_type": ReleaseType::of(&parsed.episodes),
            },
            "matches": matches,
            "draft_matches": draft_matches,
            "profiles": scores,
        }),
    ))
}

/// The error a profile gets when it scores a format that does not exist.
pub(super) fn unknown_format(id: &str) -> Failure {
    Failure::from(
        api::bad_request(
            crate::codes::UNKNOWN_FORMAT,
            "a score names a custom format that does not exist",
        )
        .with_details(serde_json::json!({ "field": "scores", "format": id })),
    )
}
