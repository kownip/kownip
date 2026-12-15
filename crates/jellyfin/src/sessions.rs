//! The app's own session: sign-out and the capabilities it reports.

use axum::extract::State;
use http::{Method, StatusCode};

use crate::auth::Caller;
use crate::context::Context;
use crate::error::Error;
use crate::routes::Routes;

/// The routes of this area.
pub(crate) fn routes(routes: Routes) -> Routes {
    routes
        .route(&[Method::POST], "/Sessions/Logout", logout)
        .route(&[Method::POST], "/Sessions/Capabilities", capabilities)
        .route(&[Method::POST], "/Sessions/Capabilities/Full", capabilities)
}

/// `POST /Sessions/Logout`: ends the caller's session.
async fn logout(State(context): State<Context>, caller: Caller) -> Result<StatusCode, Error> {
    context.auth.logout(&caller.client.token).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /Sessions/Capabilities[/Full]`: accepted. kownip does not control
/// the app remotely, so it keeps nothing.
async fn capabilities(_: Caller) -> StatusCode {
    StatusCode::NO_CONTENT
}
