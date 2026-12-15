//! The small routes around an item that the apps call while they browse:
//! extras moss does not have, display preferences, media segments and the
//! caller's watch state of an item.

use axum::extract::{Path, State};
use axum::Json;
use http::Method;
use moss_catalog::reads::FileDetail;
use moss_platform::db::DbRef;
use serde::Serialize;

use crate::auth::Caller;
use crate::browse::{self, Found};
use crate::context::Context;
use crate::error::Error;
use crate::item::{BaseItem, QueryResult, UserData};
use crate::media::TICKS_PER_MS;
use crate::query::Query;
use crate::routes::Routes;

/// The routes of this area.
pub(crate) fn routes(routes: Routes) -> Routes {
    routes
        .route(&[Method::GET], "/Items/{id}/LocalTrailers", no_items)
        .route(&[Method::GET], "/Items/{id}/SpecialFeatures", no_items)
        .route(
            &[Method::GET],
            "/Users/{id}/Items/{item}/LocalTrailers",
            no_items,
        )
        .route(
            &[Method::GET],
            "/Users/{id}/Items/{item}/SpecialFeatures",
            no_items,
        )
        .route(&[Method::GET], "/Items/{id}/Similar", no_similar)
        .route(&[Method::GET], "/Shows/{id}/Similar", no_similar)
        .route(&[Method::GET], "/Movies/{id}/Similar", no_similar)
        .route(&[Method::GET], "/Users/{id}/GroupingOptions", no_items)
        .route(&[Method::GET], "/UserViews/GroupingOptions", no_items)
        .route(&[Method::GET], "/SyncPlay/List", no_items)
        .route(
            &[Method::GET],
            "/DisplayPreferences/{id}",
            display_preferences,
        )
        .route(&[Method::GET], "/MediaSegments/{id}", media_segments)
        .route(&[Method::GET], "/UserItems/{id}/UserData", user_data)
        .route(
            &[Method::GET],
            "/Users/{id}/Items/{item}/UserData",
            user_item_data,
        )
}

/// An empty bare list: trailers, special features, grouping options and
/// SyncPlay groups moss does not have. Infuse fails a detail page without
/// the trailers and features answers.
async fn no_items(_: Caller) -> Json<[(); 0]> {
    Json([])
}

/// An empty page: Jellyfin answers similar items as a `QueryResult`.
async fn no_similar(_: Caller) -> Json<QueryResult<BaseItem>> {
    Json(QueryResult::empty())
}

/// Jellyfin's `DisplayPreferencesDto`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct DisplayPreferences {
    id: String,
    view_type: String,
    sort_by: String,
    index_by: String,
    remember_indexing: bool,
    primary_image_height: i64,
    primary_image_width: i64,
    custom_prefs: std::collections::BTreeMap<String, String>,
    scroll_direction: &'static str,
    show_backdrop: bool,
    remember_sorting: bool,
    sort_order: &'static str,
    show_sidebar: bool,
    client: String,
}

/// `GET /DisplayPreferences/{id}`: Jellyfin's defaults. moss keeps no
/// display preferences of the apps.
async fn display_preferences(
    _: Caller,
    Path(id): Path<String>,
    query: Query,
) -> Json<DisplayPreferences> {
    Json(DisplayPreferences {
        id,
        view_type: String::new(),
        sort_by: "SortName".to_string(),
        index_by: String::new(),
        remember_indexing: false,
        primary_image_height: 250,
        primary_image_width: 250,
        custom_prefs: Default::default(),
        scroll_direction: "Horizontal",
        show_backdrop: true,
        remember_sorting: false,
        sort_order: "Ascending",
        show_sidebar: false,
        client: query.get("client").unwrap_or("emby").to_string(),
    })
}

/// Jellyfin's `MediaSegmentDto`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct MediaSegment {
    id: String,
    item_id: String,
    #[serde(rename = "Type")]
    kind: &'static str,
    start_ticks: i64,
    end_ticks: i64,
}

/// The Jellyfin segment type of a moss segment kind. A post-credits scene
/// is content to watch, so it is not offered as a skip.
fn segment_type(kind: &str) -> Option<&'static str> {
    match kind {
        "intro" => Some("Intro"),
        "recap" => Some("Recap"),
        "credits" => Some("Outro"),
        "preview" => Some("Preview"),
        _ => None,
    }
}

/// The file a player starts by default: the first probed one without an
/// edition, else the first probed one.
fn default_file(files: &[FileDetail]) -> Option<&FileDetail> {
    let playable = || files.iter().filter(|f| f.playable());
    playable()
        .find(|f| f.file.edition.is_empty())
        .or_else(|| playable().next())
}

/// `GET /MediaSegments/{id}`: the intro, recap, credits and preview of the
/// file a movie or episode plays, in time order.
async fn media_segments(
    State(context): State<Context>,
    caller: Caller,
    Path(id): Path<String>,
    query: Query,
) -> Result<Json<QueryResult<MediaSegment>>, Error> {
    let media = &context.media;
    let user = browse::identity(&caller);
    let found = browse::find(media, &user, &id).await?;
    let (item_id, files) = match &found {
        Found::Movie(d) => (d.movie.id.clone(), &d.files),
        Found::Episode(d) => (d.episode.id.clone(), &d.files),
        _ => return Ok(Json(QueryResult::empty())),
    };
    let Some(file) = default_file(files) else {
        return Ok(Json(QueryResult::empty()));
    };
    let wanted = query.list("IncludeSegmentTypes");
    let key = moss_metadata::segments::content_key(file.file.size, file.file.duration_ms);
    let mut conn = media
        .db
        .acquire()
        .await
        .map_err(|e| Error::Internal(e.to_string()))?;
    let segments = moss_metadata::segments::store::playback_segments_on(
        &mut DbRef::Conn(&mut conn),
        &file.file.id,
        &key,
    )
    .await
    .map_err(|e| Error::Internal(e.to_string()))?;
    let base = crate::dto::dashless(&file.file.id);
    let items: Vec<MediaSegment> = segments
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let kind = segment_type(s.kind)?;
            if !wanted.is_empty() && !wanted.iter().any(|w| w.eq_ignore_ascii_case(kind)) {
                return None;
            }
            let end_ms = s.end_ms.unwrap_or(file.file.duration_ms);
            Some(MediaSegment {
                // One id per segment of the file: its id with the
                // segment's position in place of the last four digits.
                id: format!("{}{:04x}", &base[..base.len().saturating_sub(4)], i),
                item_id: item_id.clone(),
                kind,
                start_ticks: s.start_ms * TICKS_PER_MS,
                end_ticks: end_ms * TICKS_PER_MS,
            })
        })
        .collect();
    Ok(Json(QueryResult {
        total_record_count: items.len() as i64,
        items,
        start_index: 0,
    }))
}

async fn item_data(context: &Context, caller: &Caller, id: &str) -> Result<UserData, Error> {
    let user = browse::identity(caller);
    let found = browse::find(&context.media, &user, id).await?;
    browse::user_data(&context.media, &user, &found).await
}

/// `GET /UserItems/{id}/UserData`: the caller's watch state of an item.
async fn user_data(
    State(context): State<Context>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Json<UserData>, Error> {
    Ok(Json(item_data(&context, &caller, &id).await?))
}

/// `GET /Users/{id}/Items/{item}/UserData`.
async fn user_item_data(
    State(context): State<Context>,
    caller: Caller,
    Path((user, id)): Path<(String, String)>,
) -> Result<Json<UserData>, Error> {
    browse::same_user(&caller, &user)?;
    Ok(Json(item_data(&context, &caller, &id).await?))
}
