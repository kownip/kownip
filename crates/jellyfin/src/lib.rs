//! The API that Jellyfin apps (Infuse, Plezy) use, on a port of its own.
//!
//! The layer only translates. Every rule (sign-in, library grants, watched
//! state, the file to play) is in a moss service that `/api/v1` uses too; a
//! handler here reads the request in Jellyfin's form, calls the service and
//! writes the answer in Jellyfin's form. These routes are not in
//! `api/openapi.yaml`: `testdata/routes.txt` keeps the list of every route.
//!
//! Each area is a module that adds its routes to [`Routes`] (see [`routes`]).
//! Handlers take the shared [`Context`] as axum state, the signed-in
//! [`Caller`] or the [`ClientInfo`] as extractors, and answer an [`Error`] in
//! Jellyfin's form when they fail.
#![deny(unsafe_code)]

pub mod auth;
mod browse;
pub mod context;
pub mod dto;
pub mod error;
mod extras;
pub mod ids;
mod images;
pub mod item;
pub mod listener;
pub mod media;
mod playback;
mod playstate;
pub mod profile;
pub mod query;
mod quickconnect;
pub mod routes;
mod sessions;
mod subtitles;
mod system;
mod users;

#[cfg(test)]
mod browse_tests;
#[cfg(test)]
mod playback_tests;
#[cfg(test)]
mod tests;

pub use auth::{Caller, ClientInfo};
pub use context::{Context, Media, Playback, Server};
pub use error::Error;
pub use routes::Routes;

/// The Jellyfin version kownip says it is. The apps turn features on by it.
pub const VERSION: &str = "10.11.0";
/// The product name Jellyfin reports. Apps check it to know they talk to a
/// Jellyfin server.
pub const PRODUCT_NAME: &str = "Jellyfin Server";

/// Every route the layer serves, from every area.
pub fn routes() -> Routes {
    let routes = Routes::new();
    let routes = system::routes(routes);
    let routes = users::routes(routes);
    let routes = quickconnect::routes(routes);
    let routes = sessions::routes(routes);
    let routes = browse::routes(routes);
    let routes = images::routes(routes);
    let routes = playback::routes(routes);
    let routes = subtitles::routes(routes);
    let routes = playstate::routes(routes);
    extras::routes(routes)
}

/// The router of the listener, over `context`.
pub fn router(context: Context) -> axum::Router {
    routes().into_router(context)
}
