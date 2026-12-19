//! Export and import of custom formats, quality profiles and quality
//! definitions as files (all administrator only):
//! - `GET /api/v1/admin/rule-files/{kind}`: the file, of everything or of
//!   `ids`.
//! - `POST /api/v1/admin/rule-file-readings`: what a file holds, translated
//!   and compared with this server. It stores nothing. The text is only
//!   parsed: nothing in it is opened.
//! - `POST /api/v1/admin/rule-file-imports`: stores what the administrator
//!   took from a reading, all of it or nothing.
//! - `GET /api/v1/admin/rule-presets`, `GET /api/v1/admin/rule-presets/{id}`:
//!   the ready-made profiles of the guide that is part of kownip, and what
//!   one of them holds. They store nothing either.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::Deserialize;
use serde_json::json;

use super::{check_limits, check_profile, check_title, formats, map_error, Handler, NO_ROOM};
use moss_acquisition::quality::{blocking, Batch, BatchError, Error, New};
use moss_acquisition::rulefile::presets::{self, Guide};
use moss_acquisition::rulefile::{self, App, FileKind, Here, ReadError};
use moss_platform::api::{self, Failure};
use moss_platform::timestamp::Timestamp;
use moss_release::{CustomFormat, Profile, Quality, SizeLimits};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadingInput {
    /// What the page imports.
    kind: FileKind,
    /// The text of the file.
    text: String,
    /// The app it is from, when the administrator said so.
    #[serde(default)]
    app: Option<App>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportInput {
    #[serde(default)]
    formats: Vec<NewFormat>,
    /// A score names its format by the `ref` of a new format or the id of a
    /// stored one.
    #[serde(default)]
    profiles: Vec<NewProfile>,
    #[serde(default)]
    qualities: Vec<NewQuality>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NewFormat {
    #[serde(rename = "ref")]
    key: String,
    format: CustomFormat,
    /// The entry of the guide it is from.
    #[serde(default)]
    guide_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NewProfile {
    #[serde(flatten)]
    profile: Profile,
    /// The entry of the guide it is from.
    #[serde(default)]
    guide_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NewQuality {
    quality: Quality,
    #[serde(default)]
    limits: Option<SizeLimits>,
    #[serde(default)]
    title: Option<String>,
}

fn invalid_file(reason: &str, message: impl Into<String>) -> Failure {
    api::bad_request(crate::codes::INVALID_RULE_FILE, message)
        .with_details(json!({ "reason": reason }))
        .into()
}

fn read_error(error: ReadError) -> Failure {
    let details = match &error {
        ReadError::WrongKind(kind) => json!({ "reason": error.code(), "kind": kind }),
        ReadError::NotJson { line, column } => {
            json!({ "reason": error.code(), "line": line, "column": column })
        }
        _ => json!({ "reason": error.code() }),
    };
    api::bad_request(crate::codes::INVALID_RULE_FILE, error.text())
        .with_details(details)
        .into()
}

impl Handler {
    async fn here(&self) -> Result<Here, Error> {
        Ok(Here {
            formats: self.store.list_formats().await?,
            profile_names: self
                .store
                .list_profiles()
                .await?
                .into_iter()
                .map(|p| p.profile.name)
                .collect(),
            limits: self.store.size_overrides().await?,
            titles: self.store.titles().await?,
        })
    }
}

/// The items with these ids, in the order of `all`. Every item without ids.
fn chosen<T>(
    all: Vec<T>,
    ids: &[String],
    resource: &'static str,
    id_of: impl Fn(&T) -> &str,
) -> Result<Vec<T>, Failure> {
    if ids.is_empty() {
        return Ok(all);
    }
    if let Some(id) = ids.iter().find(|id| !all.iter().any(|x| id_of(x) == **id)) {
        return Err(api::not_found(resource, id, format!("{resource} not found")).into());
    }
    Ok(all
        .into_iter()
        .filter(|x| ids.iter().any(|id| id == id_of(x)))
        .collect())
}

pub(super) async fn export(
    State(h): State<Arc<Handler>>,
    Path(kind): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let kind = FileKind::from_key(&kind)
        .ok_or_else(|| api::not_found("rule file", &kind, "no such kind of file"))?;
    let query = api::Query::parse(request.uri().query().unwrap_or_default())?;
    let ids: Vec<String> = query
        .all("ids")
        .iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();
    let file = match kind {
        FileKind::CustomFormats => {
            let all = h.store.list_formats().await.map_err(map_error)?;
            rulefile::export_formats(&chosen(all, &ids, "format", |f| f.id.as_str())?)
        }
        FileKind::QualityProfiles => {
            let all = h.store.list_profiles().await.map_err(map_error)?;
            let formats = h.store.list_formats().await.map_err(map_error)?;
            rulefile::export_profiles(&chosen(all, &ids, "profile", |p| p.id.as_str())?, &formats)
        }
        FileKind::QualityDefinitions => {
            rulefile::export_qualities(&h.here().await.map_err(map_error)?)
        }
    };
    Ok(api::write_json(StatusCode::OK, &file))
}

pub(super) async fn read(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let input: ReadingInput = api::decode_json(request).await?;
    let here = h.here().await.map_err(map_error)?;
    // Every pattern of the file is built once to see whether it can be, so
    // this does not run on the server's own threads.
    let reading = blocking(move || rulefile::read(input.kind, &input.text, input.app, &here))
        .await
        .map_err(read_error)?;
    Ok(api::write_json(StatusCode::OK, &reading))
}

pub(super) async fn import(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let input: ImportInput = api::decode_json(request).await?;
    if input.formats.len() > rulefile::MAX_FORMATS || input.profiles.len() > rulefile::MAX_PROFILES
    {
        return Err(read_error(ReadError::TooMany));
    }
    if input.formats.is_empty() && input.profiles.is_empty() && input.qualities.is_empty() {
        return Err(read_error(ReadError::Empty));
    }
    let from_guide = input.formats.iter().any(|f| f.guide_id.is_some())
        || input.profiles.iter().any(|p| p.guide_id.is_some());
    let guide = match from_guide {
        true => Some(presets::guide().await),
        false => None,
    };
    let batch = batch_of(input, guide)?;
    h.store
        .import_rules(&batch, Timestamp::now())
        .await
        .map_err(batch_error)?;
    Ok(api::write_json(
        StatusCode::OK,
        &json!({
            "formats": batch.formats.len(),
            "profiles": batch.profiles.len(),
            "qualities": batch
                .limits
                .iter()
                .map(|(q, _)| q)
                .chain(batch.titles.iter().map(|(q, _)| q))
                .collect::<HashSet<_>>()
                .len(),
        }),
    ))
}

pub(super) async fn presets(
    State(_): State<Arc<Handler>>,
    _: Request,
) -> Result<Response, Failure> {
    let guide = presets::guide().await;
    Ok(api::write_json(
        StatusCode::OK,
        &json!({ "source": guide.source(), "items": guide.presets() }),
    ))
}

pub(super) async fn preset(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let here = h.here().await.map_err(map_error)?;
    let reading = presets::guide()
        .await
        .preset(&id, &here)
        .ok_or_else(|| api::not_found("preset", &id, "preset not found"))?;
    Ok(api::write_json(StatusCode::OK, &reading))
}

/// Checks the profiles and qualities by the rules their own routes have, and
/// gives each new format and profile its id. The store checks the formats.
fn batch_of(input: ImportInput, guide: Option<&Guide>) -> Result<Batch, Failure> {
    let unknown = || invalid_file("unknown_guide_id", "kownip has no such entry of the guide");
    let mut batch = Batch::default();
    let mut ids: HashMap<String, String> = HashMap::new();
    for new in input.formats {
        let origin = match new.guide_id {
            Some(entry) => Some(
                guide
                    .and_then(|g| g.format_origin(&entry))
                    .ok_or_else(unknown)?,
            ),
            None => None,
        };
        let id = moss_catalog::new_id();
        if ids.insert(new.key, id.clone()).is_some() {
            return Err(invalid_file(
                "duplicate_ref",
                "two new custom formats have the same ref",
            ));
        }
        batch.formats.push(New {
            id,
            item: new.format,
            origin,
        });
    }
    for NewProfile {
        mut profile,
        guide_id,
    } in input.profiles
    {
        for score in &mut profile.scores {
            if let Some(id) = ids.get(&score.format) {
                score.format = id.clone();
            }
        }
        check_profile(&profile, Some(&profile.name))?;
        let origin = match guide_id {
            Some(entry) => Some(
                guide
                    .and_then(|g| g.profile_origin(&entry, &profile))
                    .ok_or_else(unknown)?,
            ),
            None => None,
        };
        batch.profiles.push(New {
            id: moss_catalog::new_id(),
            item: profile,
            origin,
        });
    }
    for new in input.qualities {
        if let Some(limits) = new.limits {
            check_limits(&limits, Some(new.quality))?;
            batch.limits.push((new.quality, limits));
        }
        if let Some(title) = &new.title {
            check_title(title.trim())?;
            batch.titles.push((new.quality, title.trim().to_string()));
        }
    }
    Ok(batch)
}

/// The store's refusal, with the name of the format or profile at fault.
fn batch_error(BatchError { name, error }: BatchError) -> Failure {
    let (code, message) = match &error {
        Error::FormatNameTaken => (
            crate::codes::FORMAT_NAME_TAKEN,
            "another custom format already has that name",
        ),
        Error::NameTaken => (
            crate::codes::PROFILE_NAME_TAKEN,
            "another profile already has that name",
        ),
        Error::Invalid(e) => return formats::invalid_format(e, name.as_deref()),
        Error::TooMuch(limit) => return invalid_file(NO_ROOM, limit.text()),
        _ => return map_error(error),
    };
    api::conflict(code, message)
        .with_details(json!({ "field": "name", "name": name }))
        .into()
}
