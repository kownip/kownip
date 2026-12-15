//! Playback: `PlaybackInfo`, a file as a stream or a download, and the
//! encodings moss does not run.
//!
//! `PlaybackInfo` starts playback through moss's playback start with the
//! device's profile as a direct-play profile: moss picks the file, checks
//! the grants, decides whether the device can play the file as it is and
//! opens the session. kownip offers direct play only, so a file the device
//! cannot play answers `NoCompatibleStream`. The stream routes serve the
//! file's bytes through moss's byte server; Infuse asks for them without
//! `PlaybackInfo`, so they check the grants themselves through the catalog
//! reads.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::Json;
use http::{Method, StatusCode};
use moss_catalog::reads::FileDetail;
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;
use moss_playback::mediabytes::Sink;
use moss_playback::selection::MODE_DIRECT;
use moss_playback::start::{self, StartError, StartRequest, MAX_CLIENT_NAME, MAX_CLIENT_VERSION};
use serde::Serialize;
use serde_json::Value;

use crate::auth::Caller;
use crate::browse::{self, Found};
use crate::context::{Context, Media};
use crate::error::Error;
use crate::ids;
use crate::media::{self, MediaSource, TrackKind};
use crate::profile;
use crate::query::Query;
use crate::routes::Routes;

/// The routes of this area.
pub(crate) fn routes(routes: Routes) -> Routes {
    routes
        .route(
            &[Method::GET, Method::POST],
            "/Items/{id}/PlaybackInfo",
            playback_info,
        )
        .route(&[Method::GET, Method::HEAD], "/Videos/{id}/stream", stream)
        .route(
            &[Method::GET, Method::HEAD],
            "/Videos/{id}/stream.{container}",
            stream_as,
        )
        .route(
            &[Method::GET, Method::HEAD],
            "/Items/{id}/Download",
            download,
        )
        .route(&[Method::DELETE], "/Videos/ActiveEncodings", no_encodings)
}

// --- the item to play ------------------------------------------------------

/// A movie or an episode and its files.
pub(crate) struct Playable {
    /// The movie or episode id.
    pub(crate) item_id: String,
    /// The live files.
    pub(crate) files: Vec<FileDetail>,
    /// The catalog runtime in seconds; 0 unknown.
    pub(crate) runtime_s: i64,
    /// The file the request names: its `MediaSourceId`, or a media source
    /// id in the path.
    pub(crate) named: Option<String>,
}

impl Playable {
    /// The file `named`, or else the one playback start picks.
    pub(crate) fn file(&self) -> Result<&FileDetail, Error> {
        let id = match &self.named {
            Some(id) => id.clone(),
            None => {
                let files: Vec<_> = self.files.iter().map(|f| f.file.clone()).collect();
                start::choose_file(&files, "", true)
                    .map_err(|_| Error::NotFound)?
                    .id
            }
        };
        self.files
            .iter()
            .find(|f| f.file.id == id)
            .ok_or(Error::NotFound)
    }

    /// The duration to report progress against: the file's, else the
    /// catalog runtime.
    pub(crate) fn duration_ms(&self, file: Option<&FileDetail>) -> i64 {
        match file {
            Some(file) => duration_ms(std::slice::from_ref(file), self.runtime_s),
            None => duration_ms(&self.files, self.runtime_s),
        }
    }
}

/// The duration of the first probed file of `files` with one, else
/// `runtime_s` in milliseconds; 0 when neither is known.
pub(crate) fn duration_ms(files: &[FileDetail], runtime_s: i64) -> i64 {
    files
        .iter()
        .filter(|f| f.playable())
        .map(|f| f.file.duration_ms)
        .find(|d| *d > 0)
        .unwrap_or(runtime_s.max(0) * 1000)
}

/// The movie or episode `id` names (an item id or a media source id), with
/// the grants of `user`, and the file `source` names (either id form). A
/// source that is not one of its files is not found.
pub(crate) async fn playable(
    media: &Media,
    user: &identity::User,
    id: &str,
    source: Option<&str>,
) -> Result<Playable, Error> {
    let (item_id, files, runtime_s) = match browse::find(media, user, id).await? {
        Found::Movie(d) => (d.movie.id, d.files, d.movie.runtime_s),
        Found::Episode(d) => (d.episode.id, d.files, d.episode.runtime_s),
        _ => return Err(Error::NotFound),
    };
    let has = |file: &str| files.iter().any(|f| f.file.id == file);
    let path_file = Some(ids::catalog(id)).filter(|f| has(f));
    let named = match source.map(ids::catalog) {
        Some(file) if has(&file) => Some(file),
        Some(_) => return Err(Error::NotFound),
        None => path_file,
    };
    Ok(Playable {
        item_id,
        files,
        runtime_s,
        named,
    })
}

// --- PlaybackInfo ----------------------------------------------------------

/// Jellyfin's `PlaybackInfoResponse`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct PlaybackInfo {
    media_sources: Vec<MediaSource>,
    play_session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<&'static str>,
}

/// Nothing the device can play: 200 with no source, as Jellyfin answers.
/// Plezy fails on an answer without the list.
fn no_compatible_stream() -> Json<PlaybackInfo> {
    Json(PlaybackInfo {
        media_sources: Vec::new(),
        play_session_id: moss_platform::random::hex(16),
        error_code: Some("NoCompatibleStream"),
    })
}

/// What a `PlaybackInfo` request asks for, from the query and the body.
struct Asked {
    user: Option<String>,
    media_source: Option<String>,
    audio: Option<i64>,
    subtitle: Option<i64>,
    max_bitrate: Option<i64>,
    direct_play: bool,
    device: Option<Value>,
}

impl Asked {
    fn read(query: &Query, body: &Value) -> Asked {
        let value = |name: &str| -> Option<Value> {
            match query.get(name) {
                Some(v) => Some(Value::String(v.to_string())),
                None => profile::field(body, name).cloned(),
            }
        };
        let text = |name: &str| value(name).and_then(|v| profile::text(&v));
        Asked {
            user: text("UserId").filter(|u| !u.is_empty()),
            media_source: text("MediaSourceId").filter(|s| !s.is_empty()),
            audio: value("AudioStreamIndex").and_then(|v| profile::int(&v)),
            subtitle: value("SubtitleStreamIndex").and_then(|v| profile::int(&v)),
            max_bitrate: value("MaxStreamingBitrate").and_then(|v| profile::int(&v)),
            direct_play: !text("EnableDirectPlay").is_some_and(|v| v.eq_ignore_ascii_case("false")),
            device: profile::field(body, "DeviceProfile")
                .filter(|d| d.is_object())
                .cloned(),
        }
    }

    /// The subtitle formats the device takes as files, from its
    /// `SubtitleProfiles` with the `External` method; `None` when it sends
    /// none.
    fn external_subtitles(&self) -> Option<Vec<String>> {
        let profiles = profile::field(self.device.as_ref()?, "SubtitleProfiles")?.as_array()?;
        Some(
            profiles
                .iter()
                .filter(|p| {
                    profile::field(p, "Method")
                        .and_then(profile::text)
                        .is_some_and(|m| m.eq_ignore_ascii_case("External"))
                })
                .filter_map(|p| profile::field(p, "Format").and_then(profile::text))
                .collect(),
        )
    }
}

/// The body as JSON; `Null` when there is none.
pub(crate) fn json_body(body: &Bytes) -> Result<Value, Error> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(body).map_err(|_| Error::BadRequest("The body is not JSON.".into()))
}

/// The name the streams list shows for the caller's app.
fn client_name(caller: &Caller) -> String {
    caller
        .client
        .client
        .trim()
        .chars()
        .take(MAX_CLIENT_NAME)
        .collect()
}

/// The version of the caller's app, as the playback history keeps it.
fn client_version(caller: &Caller) -> String {
    caller
        .client
        .version
        .trim()
        .chars()
        .take(MAX_CLIENT_VERSION)
        .collect()
}

/// `GET|POST /Items/{id}/PlaybackInfo`: the source to play `id` (a movie,
/// an episode or a media source) directly, and the session.
async fn playback_info(
    State(context): State<Context>,
    caller: Caller,
    Path(id): Path<String>,
    query: Query,
    body: Bytes,
) -> Result<Json<PlaybackInfo>, Error> {
    let asked = Asked::read(&query, &json_body(&body)?);
    if let Some(user) = &asked.user {
        browse::same_user(&caller, user)?;
    }
    let user = browse::identity(&caller);
    let media = &context.media;
    let found = playable(media, &user, &id, asked.media_source.as_deref()).await?;
    if !asked.direct_play {
        return Ok(no_compatible_stream());
    }
    let file = found.file()?.clone();
    let Some(container) = profile::direct_container(&media::container(&file)) else {
        return Ok(no_compatible_stream());
    };
    let Some(client) = profile::client_profile(asked.device.as_ref(), asked.max_bitrate, container)
    else {
        return Ok(no_compatible_stream());
    };
    let request = StartRequest {
        profile: client,
        file_id: file.file.id.clone(),
        client_name: client_name(&caller),
        client_version: client_version(&caller),
        client_ip: caller.client.address,
        ..StartRequest::default()
    };
    let started = match context
        .playback
        .start
        .start(Some(&user), &found.item_id, request)
        .await
    {
        Ok(started) => started,
        Err(StartError::ItemNotFound(_) | StartError::FileNotInItem(_)) => {
            return Err(Error::NotFound)
        }
        Err(StartError::Internal(why)) => return Err(Error::Internal(why)),
        Err(StartError::Invalid(why)) => {
            return Err(Error::Internal(format!(
                "playback start refused the device profile: {why:?}"
            )))
        }
        Err(why) => {
            tracing::debug!(item = %found.item_id, error = %why, "jellyfin: no direct play");
            return Ok(no_compatible_stream());
        }
    };
    if started.mode != MODE_DIRECT {
        if !started.session_id.is_empty() {
            context
                .playback
                .stopper
                .stop(&user, &started.session_id)
                .await;
        }
        return Ok(no_compatible_stream());
    }
    // A file probed by this start has its tracks only now.
    let file = if file.playable() {
        file
    } else {
        playable(media, &user, &found.item_id, Some(&started.file_id))
            .await?
            .file()?
            .clone()
    };
    let session = if started.session_id.is_empty() {
        moss_platform::random::hex(16)
    } else {
        started.session_id.clone()
    };
    let mut source = MediaSource::of(&file);
    source.default_audio_stream_index = chosen(&file, TrackKind::Audio, asked.audio)
        .or_else(|| media::stream_index(&file, TrackKind::Audio, started.tracks.audio));
    source.default_subtitle_stream_index = match asked.subtitle {
        Some(index) if index < 0 => None,
        asked_index => chosen(&file, TrackKind::Subtitle, asked_index)
            .or_else(|| media::stream_index(&file, TrackKind::Subtitle, started.tracks.subtitle)),
    };
    let token = &caller.client.token;
    let session_query: String = url::form_urlencoded::byte_serialize(session.as_bytes()).collect();
    source.direct_stream_url = Some(media::with_token(
        format!(
            "/Videos/{}/stream.{}?Static=true&MediaSourceId={}&PlaySessionId={session_query}",
            found.item_id,
            media::container(&file),
            source.id
        ),
        token,
        '&',
    ));
    let accepted = asked.external_subtitles();
    source.deliver_subtitles(&found.item_id, token, |codec| {
        media::subtitle_format(codec, accepted.as_deref())
    });
    Ok(Json(PlaybackInfo {
        media_sources: vec![source],
        play_session_id: session,
        error_code: None,
    }))
}

/// `index` when it names a track of `kind` in `file`.
fn chosen(file: &FileDetail, kind: TrackKind, index: Option<i64>) -> Option<i64> {
    let index = index?;
    media::stream_track(file, index)
        .filter(|t| t.kind == kind)
        .map(|_| index)
}

// --- the file --------------------------------------------------------------

/// `GET|HEAD /Videos/{id}/stream`.
async fn stream(
    State(context): State<Context>,
    caller: Caller,
    Path(id): Path<String>,
    query: Query,
    request: Request,
) -> Result<Response, Error> {
    serve_stream(&context, &caller, &id, None, &query, request).await
}

/// `GET|HEAD /Videos/{id}/stream.{container}`.
async fn stream_as(
    State(context): State<Context>,
    caller: Caller,
    Path((id, container)): Path<(String, String)>,
    query: Query,
    request: Request,
) -> Result<Response, Error> {
    serve_stream(&context, &caller, &id, Some(&container), &query, request).await
}

/// The file of `id` and `MediaSourceId` as it is, inline, with ranges. A
/// request that is not `Static=true` gets the file too when it asks for no
/// other container: moss does not remux here. A `PlaySessionId` of a moss
/// session of the caller counts the bytes for that session, as the signed
/// links do.
async fn serve_stream(
    context: &Context,
    caller: &Caller,
    id: &str,
    container: Option<&str>,
    query: &Query,
    request: Request,
) -> Result<Response, Error> {
    let user = browse::identity(caller);
    let found = playable(&context.media, &user, id, query.get("MediaSourceId")).await?;
    let file = found.file()?;
    let wants_other = container.is_some_and(|c| {
        profile::direct_container(c) != profile::direct_container(&media::container(file))
    });
    if query.bool("Static") != Some(true) && wants_other {
        return Err(Error::BadRequest(
            "kownip plays files as they are: ask with Static=true.".into(),
        ));
    }
    let playback = &context.playback;
    let now = Timestamp::now();
    let sink = query
        .get("PlaySessionId")
        .filter(|session| playback.sessions.is_listed_for(session, &user.id, now))
        .map(|session| {
            playback.sessions.touch(session, now);
            let sessions = Arc::clone(&playback.sessions);
            let session = session.to_string();
            Sink(Arc::new(move |n| {
                sessions.add_bytes(&session, n, Timestamp::now())
            }))
        });
    let response = playback.downloads.play(&file.file.id, request).await;
    Ok(playback.counter.wrap(sink, response))
}

/// `GET|HEAD /Items/{id}/Download`: the file as an attachment. Whoever may
/// see the library may download its files, as in `/api/v1`.
async fn download(
    State(context): State<Context>,
    caller: Caller,
    Path(id): Path<String>,
    query: Query,
    request: Request,
) -> Result<Response, Error> {
    let user = browse::identity(&caller);
    let found = playable(&context.media, &user, &id, query.get("MediaSourceId")).await?;
    let file = found.file()?;
    let response = context
        .playback
        .downloads
        .serve(&file.file.id, request)
        .await;
    Ok(context.playback.counter.wrap(None, response))
}

/// `DELETE /Videos/ActiveEncodings`: moss runs no encoding for these apps.
async fn no_encodings(_: Caller) -> StatusCode {
    StatusCode::NO_CONTENT
}
