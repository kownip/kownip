//! `GET /api/v1/admin/delay-profiles` and `PUT
//! /api/v1/admin/delay-profiles/{id}`: how long a found release waits before
//! an automatic download. There is one profile, `default`.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{protocol_key, Handler};
use moss_acquisition::delays::{StoredDelay, MAX_DELAY_MINUTES};
use moss_platform::api::{self, Expected, Failure, Got, Invalid};
use moss_release::{DelayProfile, Protocol, MAX_SCORE};

/// A delay profile as the routes show it.
#[derive(Serialize)]
struct DelayView<'a> {
    id: &'a str,
    enable_usenet: bool,
    enable_torrent: bool,
    preferred_protocol: Option<&'static str>,
    usenet_delay: u32,
    torrent_delay: u32,
    bypass_if_highest_quality: bool,
    bypass_if_above_score: bool,
    minimum_score: i32,
    tags: &'a [String],
    order: i64,
}

fn view(stored: &StoredDelay) -> DelayView<'_> {
    let p = &stored.profile;
    DelayView {
        id: &stored.id,
        enable_usenet: p.enable_usenet,
        enable_torrent: p.enable_torrent,
        preferred_protocol: p.preferred_protocol.map(protocol_key),
        usenet_delay: p.usenet_delay,
        torrent_delay: p.torrent_delay,
        bypass_if_highest_quality: p.bypass_if_highest_quality,
        bypass_if_above_score: p.bypass_if_above_score,
        minimum_score: p.minimum_score,
        tags: &stored.tags,
        order: stored.order,
    }
}

/// The body of a replace. Every field is required but `preferred_protocol`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DelayBody {
    enable_usenet: bool,
    enable_torrent: bool,
    #[serde(default)]
    preferred_protocol: Option<String>,
    usenet_delay: i64,
    torrent_delay: i64,
    bypass_if_highest_quality: bool,
    bypass_if_above_score: bool,
    minimum_score: i64,
}

fn refuse(invalid: Invalid, message: String) -> Failure {
    invalid
        .error(crate::codes::INVALID_DELAY_PROFILE, message)
        .into()
}

/// A number of `min` to `max`.
fn number<T: TryFrom<i64>>(
    field: &'static str,
    value: i64,
    min: i64,
    max: i64,
) -> Result<T, Failure> {
    (min..=max)
        .contains(&value)
        .then(|| T::try_from(value).ok())
        .flatten()
        .ok_or_else(|| {
            refuse(
                Invalid::new(field, Expected::Integer, Got::OutOfRange).range(min, max),
                format!("{field} must be between {min} and {max}"),
            )
        })
}

impl DelayBody {
    fn check(self) -> Result<DelayProfile, Failure> {
        if !self.enable_usenet && !self.enable_torrent {
            return Err(refuse(
                Invalid::new("enable_usenet", Expected::OneOf, Got::Invalid),
                "at least one of Usenet and torrents must be on".into(),
            ));
        }
        let preferred_protocol = match self.preferred_protocol.as_deref() {
            None => None,
            Some("usenet") => Some(Protocol::Usenet),
            Some("torrent") => Some(Protocol::Torrent),
            Some(_) => {
                return Err(refuse(
                    Invalid::new("preferred_protocol", Expected::OneOf, Got::Unknown)
                        .allowed(["usenet", "torrent"]),
                    "preferred_protocol must be usenet, torrent or null".into(),
                ))
            }
        };
        let max = i64::from(MAX_DELAY_MINUTES);
        let score = i64::from(MAX_SCORE);
        let profile = DelayProfile {
            enable_usenet: self.enable_usenet,
            enable_torrent: self.enable_torrent,
            preferred_protocol,
            usenet_delay: number("usenet_delay", self.usenet_delay, 0, max)?,
            torrent_delay: number("torrent_delay", self.torrent_delay, 0, max)?,
            bypass_if_highest_quality: self.bypass_if_highest_quality,
            bypass_if_above_score: self.bypass_if_above_score,
            minimum_score: number("minimum_score", self.minimum_score, -score, score)?,
        };
        if preferred_protocol.is_some_and(|p| !profile.allows(p)) {
            return Err(refuse(
                Invalid::new("preferred_protocol", Expected::OneOf, Got::Invalid),
                "the preferred protocol must be on".into(),
            ));
        }
        Ok(profile)
    }
}

pub(super) async fn list_delay_profiles(
    State(h): State<Arc<Handler>>,
) -> Result<Response, Failure> {
    let stored = h.delays.list().await.map_err(Failure::internal)?;
    let items: Vec<DelayView> = stored.iter().map(view).collect();
    Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
}

/// Replaces the rules of a profile. The held releases are looked at again at
/// once, so a shorter delay lets them go.
pub(super) async fn put_delay_profile(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let body: DelayBody = api::decode_json(request).await?;
    let profile = body.check()?;
    let stored = h
        .delays
        .put(&id, &profile)
        .await
        .map_err(Failure::internal)?
        .ok_or_else(|| {
            Failure::from(api::not_found(
                "delay_profile",
                &id,
                "no such delay profile",
            ))
        })?;
    h.rules.recheck();
    Ok(api::write_json(StatusCode::OK, &view(&stored)))
}
