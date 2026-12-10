//! Carries the signed-in user through a request and answers which libraries
//! they may see. Port of `internal/platform/identity`.
//!
//! Go keeps the user in a `context.Context`; the Rust port keeps it in the
//! request's [`http::Extensions`] and passes `Option<&User>` to the functions,
//! which is the same information without the context plumbing.

use std::collections::HashSet;
use std::convert::Infallible;
use std::error::Error as StdError;

use async_trait::async_trait;
use axum::extract::{FromRequestParts, OptionalFromRequestParts};
use http::request::Parts;
use http::Extensions;

use crate::platform::api::{self, Failure};

/// The error an [`Access`] implementation reports.
pub type Error = Box<dyn StdError + Send + Sync>;

/// The identity of a signed-in user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct User {
    /// The user id.
    pub id: String,
    /// The sign-in name.
    pub username: String,
    /// The name shown in the UI.
    pub display_name: String,
    /// Whether the user is an administrator.
    pub is_admin: bool,
}

/// The user carried by a request, for everything that reads the identity out of
/// request extensions. As a handler argument it answers 401 without a signed-in
/// user; `Option<CurrentUser>` accepts that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentUser(pub User);

impl<S: Sync> FromRequestParts<S> for CurrentUser {
    type Rejection = Failure;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Failure> {
        parts.extensions.get().cloned().ok_or_else(sign_in_required)
    }
}

impl<S: Sync> OptionalFromRequestParts<S> for CurrentUser {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Option<Self>, Infallible> {
        Ok(parts.extensions.get().cloned())
    }
}

/// The 401 for a request without a signed-in user.
pub fn sign_in_required() -> Failure {
    api::error(api::ErrorCode::Unauthenticated, "sign in required").into()
}

/// Stores `user` in the extensions, as `WithUser` does with a context.
pub fn with_user(extensions: &mut Extensions, user: User) {
    extensions.insert(CurrentUser(user));
}

/// The user in the extensions, if the request was authenticated.
pub fn user_from(extensions: &Extensions) -> Option<&User> {
    extensions.get::<CurrentUser>().map(|u| &u.0)
}

/// The sign-in session a request authenticated with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentSession(pub String);

/// Stores the session id in the extensions.
pub fn with_session(extensions: &mut Extensions, session_id: String) {
    extensions.insert(CurrentSession(session_id));
}

/// The id of the session the request authenticated with, if any.
pub fn session_from(extensions: &Extensions) -> Option<&str> {
    extensions.get::<CurrentSession>().map(|s| s.0.as_str())
}

/// Marks a request whose session's user signed in, or re-authenticated, in the
/// last ten minutes (`auth::Service::signed_in_recently` over
/// `users::AuthSession::signed_in_at`). Only the session lookup sets it, so a
/// request without a session never has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecentSignIn;

/// Marks the request's session as signed in recently.
pub fn with_recent_sign_in(extensions: &mut Extensions) {
    extensions.insert(RecentSignIn);
}

/// Whether the request's session signed in in the last ten minutes.
pub fn signed_in_recently(extensions: &Extensions) -> bool {
    extensions.get::<RecentSignIn>().is_some()
}

/// The 403 for an action that gives a lasting way in or more power: a stolen
/// session must not be able to do it. `action` names it, such as "adding a
/// passkey".
pub fn recent_sign_in_required(action: &str) -> Failure {
    api::error(
        api::ErrorCode::RecentSignInRequired,
        format!(
            "{action} needs a sign-in in the last 10 minutes; confirm with POST /api/v1/auth/reauthenticate"
        ),
    )
    .into()
}

/// Fails with [`recent_sign_in_required`] unless the request's session signed
/// in in the last ten minutes.
pub fn require_recent_sign_in(extensions: &Extensions, action: &str) -> Result<(), Failure> {
    if signed_in_recently(extensions) {
        Ok(())
    } else {
        Err(recent_sign_in_required(action))
    }
}

/// A sign-in session ended: signed out, revoked, or its user disabled.
/// Long-lived connections opened with the session watch for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEnd {
    /// One session.
    Session(String),
    /// Every session of a user, except `keep` when set.
    User {
        /// The user.
        user_id: String,
        /// The session that stays open.
        keep: Option<String>,
    },
}

impl SessionEnd {
    /// Whether this ends session `session_id` of user `user_id`.
    pub fn covers(&self, user_id: &str, session_id: &str) -> bool {
        match self {
            SessionEnd::Session(id) => id == session_id,
            SessionEnd::User { user_id: u, keep } => {
                u == user_id && keep.as_deref() != Some(session_id)
            }
        }
    }
}

/// Answers which libraries a user may see. It is the one question the features
/// ask of the accounts package, so they do not depend on it.
#[async_trait]
pub trait Access: Send + Sync {
    /// The ids of the libraries `user_id` may see.
    async fn libraries(&self, user_id: &str) -> Result<Vec<String>, Error>;

    /// As [`Access::libraries`], on a connection the caller holds, so a request
    /// path that already holds one does not take a second (handoff O34). A
    /// service that has no held-connection form keeps the default, which takes
    /// its own.
    async fn libraries_on(
        &self,
        _db: &mut crate::platform::db::DbRef<'_>,
        user_id: &str,
    ) -> Result<Vec<String>, Error> {
        self.libraries(user_id).await
    }
}

/// A predicate over library ids.
pub type LibraryFilter = Box<dyn Fn(&str) -> bool + Send + Sync>;

/// Returns a predicate over library ids for `user`. A missing `Access` allows
/// everything (tests and tools without accounts). A request with no signed-in
/// user sees nothing, and an administrator sees everything.
pub async fn visible(
    user: Option<&User>,
    access: Option<&dyn Access>,
) -> Result<LibraryFilter, Error> {
    visible_on(None, user, access).await
}

/// [`visible`] with the connection the caller holds, when there is one.
pub async fn visible_on(
    db: Option<&mut crate::platform::db::DbRef<'_>>,
    user: Option<&User>,
    access: Option<&dyn Access>,
) -> Result<LibraryFilter, Error> {
    let Some(access) = access else {
        return Ok(Box::new(|_| true));
    };
    let Some(user) = user else {
        return Ok(Box::new(|_| false));
    };
    if user.is_admin {
        return Ok(Box::new(|_| true));
    }
    let ids = match db {
        Some(db) => access.libraries_on(db, &user.id).await?,
        None => access.libraries(&user.id).await?,
    };
    let set: HashSet<String> = ids.into_iter().collect();
    Ok(Box::new(move |id: &str| set.contains(id)))
}

/// Whether the user may see `library_id`.
pub async fn can_see(
    user: Option<&User>,
    access: Option<&dyn Access>,
    library_id: &str,
) -> Result<bool, Error> {
    can_see_on(None, user, access, library_id).await
}

/// [`can_see`] with the connection the caller holds, when there is one.
pub async fn can_see_on(
    db: Option<&mut crate::platform::db::DbRef<'_>>,
    user: Option<&User>,
    access: Option<&dyn Access>,
    library_id: &str,
) -> Result<bool, Error> {
    let filter = visible_on(db, user, access).await?;
    Ok(filter(library_id))
}

/// [`visible`] as data, for callers that filter in SQL: `all` is true when
/// every library is visible, otherwise `ids` lists the visible ones (none for a
/// request with no signed-in user).
pub async fn visible_libraries(
    user: Option<&User>,
    access: Option<&dyn Access>,
) -> Result<(bool, Vec<String>), Error> {
    visible_libraries_on(None, user, access).await
}

/// [`visible_libraries`] with the connection the caller holds, when there is
/// one.
pub async fn visible_libraries_on(
    db: Option<&mut crate::platform::db::DbRef<'_>>,
    user: Option<&User>,
    access: Option<&dyn Access>,
) -> Result<(bool, Vec<String>), Error> {
    let Some(access) = access else {
        return Ok((true, Vec::new()));
    };
    let Some(user) = user else {
        return Ok((false, Vec::new()));
    };
    if user.is_admin {
        return Ok((true, Vec::new()));
    }
    let ids = match db {
        Some(db) => access.libraries_on(db, &user.id).await?,
        None => access.libraries(&user.id).await?,
    };
    Ok((false, ids))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(Vec<String>);

    #[async_trait]
    impl Access for Fixed {
        async fn libraries(&self, _user_id: &str) -> Result<Vec<String>, Error> {
            Ok(self.0.clone())
        }
    }

    struct Failing;

    #[async_trait]
    impl Access for Failing {
        async fn libraries(&self, _user_id: &str) -> Result<Vec<String>, Error> {
            Err("boom".into())
        }
    }

    #[test]
    fn user_from_empty() {
        let extensions = Extensions::new();
        assert_eq!(user_from(&extensions), None);
    }

    #[test]
    fn with_user_round_trip() {
        let want = User {
            id: "u1".into(),
            username: "alice".into(),
            display_name: "Alice".into(),
            is_admin: true,
        };
        let mut extensions = Extensions::new();
        with_user(&mut extensions, want.clone());
        assert_eq!(user_from(&extensions), Some(&want));
    }

    /// `CurrentUser` as a handler argument: the user, or the 401 the access
    /// level gives. The optional form never refuses.
    #[tokio::test]
    async fn the_current_user_is_a_handler_argument() {
        use axum::handler::Handler as _;
        use http_body_util::BodyExt as _;

        async fn name(CurrentUser(user): CurrentUser) -> String {
            user.username
        }
        async fn maybe(user: Option<CurrentUser>) -> String {
            user.map_or("nobody".to_string(), |CurrentUser(user)| user.username)
        }
        let request = |signed_in: bool| {
            let mut request = axum::extract::Request::new(axum::body::Body::empty());
            if signed_in {
                let user = User {
                    username: "alice".into(),
                    ..User::default()
                };
                with_user(request.extensions_mut(), user);
            }
            request
        };
        let text = |response: axum::response::Response| async {
            let body = response.into_body().collect().await.unwrap().to_bytes();
            String::from_utf8(body.to_vec()).unwrap()
        };

        assert_eq!(text(name.call(request(true), ()).await).await, "alice");
        assert_eq!(text(maybe.call(request(true), ()).await).await, "alice");
        assert_eq!(text(maybe.call(request(false), ()).await).await, "nobody");
        let refused = name.call(request(false), ()).await;
        assert_eq!(refused.status(), http::StatusCode::UNAUTHORIZED);
        let body: serde_json::Value = serde_json::from_str(&text(refused).await).unwrap();
        assert_eq!(body["error"]["code"], "unauthenticated");
        assert_eq!(body["error"]["message"], "sign in required");
    }

    #[tokio::test]
    async fn visible_allows_everything_without_access() {
        let filter = visible(None, None).await.unwrap();
        assert!(filter("anything"));
    }

    #[tokio::test]
    async fn visible_hides_everything_without_a_user() {
        let access = Fixed(vec!["lib".into()]);
        let filter = visible(None, Some(&access)).await.unwrap();
        assert!(!filter("lib"));
    }

    #[tokio::test]
    async fn visible_lists_the_users_libraries() {
        let access = Fixed(vec!["a".into(), "b".into()]);
        let user = User {
            id: "u1".into(),
            ..User::default()
        };
        let filter = visible(Some(&user), Some(&access)).await.unwrap();
        assert!(filter("a"));
        assert!(filter("b"));
        assert!(!filter("c"));
        assert!(can_see(Some(&user), Some(&access), "a").await.unwrap());
        assert!(!can_see(Some(&user), Some(&access), "c").await.unwrap());
        let (all, ids) = visible_libraries(Some(&user), Some(&access)).await.unwrap();
        assert!(!all);
        assert_eq!(ids, vec!["a".to_string(), "b".to_string()]);
    }

    #[tokio::test]
    async fn administrators_see_everything() {
        let access = Fixed(Vec::new());
        let admin = User {
            id: "u1".into(),
            is_admin: true,
            ..User::default()
        };
        let filter = visible(Some(&admin), Some(&access)).await.unwrap();
        assert!(filter("anything"));
        let (all, ids) = visible_libraries(Some(&admin), Some(&access))
            .await
            .unwrap();
        assert!(all);
        assert!(ids.is_empty());
    }

    #[tokio::test]
    async fn access_errors_are_returned() {
        let user = User {
            id: "u1".into(),
            ..User::default()
        };
        assert!(visible(Some(&user), Some(&Failing)).await.is_err());
        assert!(visible_libraries(Some(&user), Some(&Failing))
            .await
            .is_err());
    }
}
