//! Item art: the bytes of an image, and the list of an item's images.
//!
//! The bytes are served here, never through a redirect: Infuse does not
//! follow one for an image. A signed-in request reads through the caller's
//! library grants. Players often fetch images without a token, so a request
//! without a session gets the image only when its `tag` is the image's id,
//! which only a list the app could see gave it.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use moss_catalog::image_sizes;
use moss_catalog::reads::ReadError;
use moss_catalog::{
    Image, IMAGE_BACKDROP, IMAGE_LOGO, IMAGE_POSTER, IMAGE_STILL, IMAGE_THUMB, OWNER_EPISODE,
    OWNER_MOVIE, OWNER_SEASON, OWNER_SERIES,
};
use moss_platform::identity;
use serde::Serialize;

use crate::auth::{Caller, ClientInfo};
use crate::browse;
use crate::context::{Context, Media};
use crate::error::Error;
use crate::ids;
use crate::query::Query;
use crate::routes::Routes;

/// The owners an item id may name, in the order they are tried.
const OWNERS: [&str; 4] = [OWNER_MOVIE, OWNER_SERIES, OWNER_SEASON, OWNER_EPISODE];

/// The routes of this area.
pub(crate) fn routes(routes: Routes) -> Routes {
    routes
        .route(&[Method::GET], "/Items/{id}/Images", infos)
        .route(
            &[Method::GET, Method::HEAD],
            "/Items/{id}/Images/{kind}",
            image,
        )
        .route(
            &[Method::GET, Method::HEAD],
            "/Items/{id}/Images/{kind}/{index}",
            image_at,
        )
        .route(
            &[Method::GET, Method::HEAD],
            "/Users/{id}/Images/Primary",
            user_image,
        )
}

/// The moss kinds that answer a Jellyfin image type of an owner, in order.
fn kinds(owner: &str, image_type: &str) -> &'static [&'static str] {
    match (image_type.to_ascii_lowercase().as_str(), owner) {
        ("primary", OWNER_EPISODE) => &[IMAGE_STILL, IMAGE_THUMB],
        ("primary", _) => &[IMAGE_POSTER],
        ("backdrop", _) => &[IMAGE_BACKDROP],
        ("logo", _) => &[IMAGE_LOGO],
        ("thumb", OWNER_EPISODE) => &[IMAGE_THUMB, IMAGE_STILL],
        ("thumb", _) => &[IMAGE_BACKDROP],
        _ => &[],
    }
}

/// The Jellyfin image type of a moss image of an owner.
fn image_type(owner: &str, kind: &str) -> Option<&'static str> {
    match (kind, owner) {
        (IMAGE_POSTER, _) => Some("Primary"),
        (IMAGE_STILL, OWNER_EPISODE) => Some("Primary"),
        (IMAGE_THUMB, OWNER_EPISODE) => Some("Thumb"),
        (IMAGE_BACKDROP, _) => Some("Backdrop"),
        (IMAGE_LOGO, _) => Some("Logo"),
        _ => None,
    }
}

/// The owner kind of `id` and its art, read with the caller's grants.
async fn owned_art(
    media: &Media,
    user: &identity::User,
    id: &str,
) -> Result<(&'static str, Vec<Image>), Error> {
    for owner in OWNERS {
        match media.reads.art(Some(user), owner, id).await {
            Ok(images) if !images.is_empty() => return Ok((owner, images)),
            Ok(_) | Err(ReadError::NotFound { .. }) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(Error::NotFound)
}

/// The signed-in caller of a request with a token of an open session.
async fn signed_in(context: &Context, client: &ClientInfo) -> Option<identity::User> {
    if client.token.is_empty() {
        return None;
    }
    let found = context.auth.authenticate(&client.token).await.ok()?;
    Some(identity::User {
        id: found.user.id,
        username: found.user.username,
        display_name: found.user.display_name,
        is_admin: found.user.is_admin,
    })
}

/// The image of type `image_type` of item `id` for this request.
async fn pick(
    context: &Context,
    client: &ClientInfo,
    query: &Query,
    id: &str,
    image_type: &str,
) -> Result<Image, Error> {
    let media = &context.media;
    let id = ids::catalog(id);
    match signed_in(context, client).await {
        Some(user) => {
            let (owner, images) = owned_art(media, &user, &id).await?;
            let wanted = kinds(owner, image_type);
            // The first kind whose file is on disk; a still not downloaded
            // yet gives way to the thumbnail.
            let candidates: Vec<&Image> = wanted
                .iter()
                .filter_map(|kind| images.iter().find(|i| i.kind == *kind))
                .collect();
            candidates
                .iter()
                .find(|i| moss_catalog::art_files::exists(&media.data_dir, i))
                .or(candidates.first())
                .map(|i| (*i).clone())
                .ok_or(Error::NotFound)
        }
        None => {
            let Some(tag) = query.get("tag") else {
                return Err(Error::Unauthorized);
            };
            for owner in OWNERS {
                if let Some(image) = media.reads.art_by_id(owner, &id, tag).await? {
                    if kinds(owner, image_type).contains(&image.kind.as_str()) {
                        return Ok(image);
                    }
                    return Err(Error::NotFound);
                }
            }
            Err(Error::NotFound)
        }
    }
}

/// The width an image request asks for, snapped to a stored copy's width;
/// `None` for the stored file.
fn width(query: &Query) -> Option<u32> {
    let asked = ["maxWidth", "width", "fillWidth"]
        .iter()
        .filter_map(|name| query.int(name))
        .filter(|w| *w > 0)
        .max()?;
    image_sizes::snap(asked as u64)
}

/// What an image request sends besides the image it names.
struct Ask<'a> {
    method: &'a Method,
    headers: &'a HeaderMap,
    client: &'a ClientInfo,
    query: &'a Query,
}

async fn serve(
    context: &Context,
    ask: Ask<'_>,
    id: &str,
    image_type: &str,
    index: i64,
) -> Result<Response, Error> {
    let Ask {
        method,
        headers,
        client,
        query,
    } = ask;
    if index != 0 {
        return Err(Error::NotFound);
    }
    let image = pick(context, client, query, id, image_type).await?;
    let file = moss_catalog::art_files::load(&context.media.data_dir, &image, width(query))
        .await
        .ok_or(Error::NotFound)?;
    let etag = file.etag();
    let cache = if query.get("tag").is_some() {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"));
    let mut response = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let length = file.bytes.len();
        let body = if *method == Method::HEAD {
            Body::empty()
        } else {
            Body::from(file.bytes)
        };
        let mut response = Response::new(body);
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(file.content_type),
        );
        response
            .headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(length));
        response
    };
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Ok(response)
}

/// `GET|HEAD /Items/{id}/Images/{kind}`.
async fn image(
    State(context): State<Context>,
    method: Method,
    headers: HeaderMap,
    client: ClientInfo,
    query: Query,
    Path((id, kind)): Path<(String, String)>,
) -> Result<Response, Error> {
    let ask = Ask {
        method: &method,
        headers: &headers,
        client: &client,
        query: &query,
    };
    serve(&context, ask, &id, &kind, 0).await
}

/// `GET|HEAD /Items/{id}/Images/{kind}/{index}`.
async fn image_at(
    State(context): State<Context>,
    method: Method,
    headers: HeaderMap,
    client: ClientInfo,
    query: Query,
    Path((id, kind, index)): Path<(String, String, String)>,
) -> Result<Response, Error> {
    let index = index.parse::<i64>().map_err(|_| Error::NotFound)?;
    let ask = Ask {
        method: &method,
        headers: &headers,
        client: &client,
        query: &query,
    };
    serve(&context, ask, &id, &kind, index).await
}

/// `GET|HEAD /Users/{id}/Images/Primary`: moss users have no picture.
async fn user_image() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// Jellyfin's `ImageInfo`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct ImageInfo {
    image_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    image_index: Option<i64>,
    image_tag: String,
    size: i64,
}

/// `GET /Items/{id}/Images`: the images of an item.
async fn infos(
    State(context): State<Context>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Json<Vec<ImageInfo>>, Error> {
    let user = browse::identity(&caller);
    let (owner, images) = match owned_art(&context.media, &user, &ids::catalog(&id)).await {
        Ok(found) => found,
        Err(Error::NotFound) => {
            // An item with no art has an empty list; one the caller cannot
            // see is not found.
            browse::find(&context.media, &user, &id).await?;
            return Ok(Json(Vec::new()));
        }
        Err(e) => return Err(e),
    };
    let mut out: Vec<ImageInfo> = Vec::new();
    for image in &images {
        let Some(image_type) = image_type(owner, &image.kind) else {
            continue;
        };
        if out.iter().any(|i| i.image_type == image_type) {
            continue;
        }
        out.push(ImageInfo {
            image_type,
            image_index: (image_type == "Backdrop").then_some(0),
            image_tag: image.id.clone(),
            size: image.size_bytes.unwrap_or(0),
        });
    }
    Ok(Json(out))
}
