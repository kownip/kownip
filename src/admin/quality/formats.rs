//! The custom format routes (all administrator only):
//! - `GET`, `POST /api/v1/admin/custom-formats`; `GET`, `PUT`, `DELETE
//!   /api/v1/admin/custom-formats/{id}`.
//! - `POST /api/v1/admin/custom-format-tests`: parse a release name and say
//!   which formats match it and what each profile scores it.

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::store::StoredFormat;
use super::{id_param, lookup_error, map_error, no_content, Handler};
use crate::platform::api::{self, Failure};
use crate::release::{parse, Candidate, Compiled, CustomFormat, FormatSet, ReleaseType};
use crate::timestamp::Timestamp;

/// The longest release name the test route reads, in bytes.
const MAX_NAME: usize = 1000;

/// A format as the routes show it: its id, then its own fields.
#[derive(Debug, Serialize)]
pub(super) struct FormatBody<'a> {
    id: &'a str,
    #[serde(flatten)]
    format: &'a CustomFormat,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl<'a> FormatBody<'a> {
    fn new(stored: &'a StoredFormat) -> FormatBody<'a> {
        FormatBody {
            id: &stored.id,
            format: &stored.format,
            created_at: stored.created_at,
            updated_at: stored.updated_at,
        }
    }
}

/// A format that breaks a rule is a 400 `invalid_format` whose `details` hold
/// the stable reason code and, for a condition, its 0-based index.
async fn read_format(request: Request) -> Result<CustomFormat, Failure> {
    let format: CustomFormat = api::decode_json(request).await?;
    check_format(&format)?;
    Ok(format)
}

fn check_format(format: &CustomFormat) -> Result<(), Failure> {
    format.validate().map_err(|e| {
        Failure::from(
            api::bad_request(api::ErrorCode::InvalidFormat, e.to_string()).with_details(
                serde_json::json!({
                    "reason": e.code(),
                    "condition": e.index(),
                }),
            ),
        )
    })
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
}

impl Handler {
    pub(super) async fn list_formats(&self, _request: Request) -> Result<Response, Failure> {
        let stored = self.store.list_formats().await.map_err(map_error)?;
        let items: Vec<FormatBody> = stored.iter().map(FormatBody::new).collect();
        Ok(api::write_json(
            StatusCode::OK,
            &serde_json::json!({ "items": items }),
        ))
    }

    pub(super) async fn get_format(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let stored = self
            .store
            .get_format(&id)
            .await
            .map_err(lookup_error("format", &id))?;
        Ok(api::write_json(StatusCode::OK, &FormatBody::new(&stored)))
    }

    pub(super) async fn create_format(&self, request: Request) -> Result<Response, Failure> {
        let format = read_format(request).await?;
        let id = crate::catalog::new_id();
        let stored = self
            .store
            .create_format(&id, &format, Timestamp::now())
            .await
            .map_err(map_error)?;
        Ok(api::write_json(
            StatusCode::CREATED,
            &FormatBody::new(&stored),
        ))
    }

    pub(super) async fn put_format(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let format = read_format(request).await?;
        let stored = self
            .store
            .update_format(&id, &format, Timestamp::now())
            .await
            .map_err(lookup_error("format", &id))?;
        Ok(api::write_json(StatusCode::OK, &FormatBody::new(&stored)))
    }

    pub(super) async fn delete_format(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        self.store
            .delete_format(&id, Timestamp::now())
            .await
            .map_err(lookup_error("format", &id))?;
        Ok(no_content())
    }

    pub(super) async fn test_release(&self, request: Request) -> Result<Response, Failure> {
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
                    api::ErrorCode::InvalidReleaseName,
                    format!("The release name needs 1 to {MAX_NAME} bytes."),
                )
                .into());
        }
        if let Some(draft) = &input.format {
            check_format(draft)?;
        }
        let formats = self.store.list_formats().await.map_err(map_error)?;
        let profiles = self.store.list_profiles().await.map_err(map_error)?;
        let set = FormatSet::new(formats.iter().map(|f| (f.id.as_str(), &f.format)));

        let parsed = parse(&input.name);
        let candidate = Candidate {
            name: &input.name,
            parsed: &parsed,
            size_bytes: input.size_bytes,
            flags: &input.flags,
        };
        let matched = set.matching(&candidate);
        let draft_matches = input
            .format
            .as_ref()
            .and_then(|f| Compiled::new(f).ok())
            .map(|c| c.matches(&candidate));

        let matches: Vec<_> = formats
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
                    "languages": parsed.languages,
                    "release_type": ReleaseType::of(&parsed.episodes),
                },
                "matches": matches,
                "draft_matches": draft_matches,
                "profiles": scores,
            }),
        ))
    }
}

/// The error a profile gets when it scores a format that does not exist.
pub(super) fn unknown_format(id: &str) -> Failure {
    Failure::from(
        api::bad_request(
            api::ErrorCode::UnknownFormat,
            "a score names a custom format that does not exist",
        )
        .with_details(serde_json::json!({ "field": "scores", "format": id })),
    )
}
