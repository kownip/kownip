//! Carries the signed-in user through a request and answers which libraries
//! they may see. Port of `internal/platform/identity`.
//!
//! Go keeps the user in a `context.Context`; the Rust port keeps it in the
//! request's [`http::Extensions`] and passes `Option<&User>` to the functions,
//! which is the same information without the context plumbing.

use http::Extensions;
use std::collections::HashSet;
use std::error::Error as StdError;

use async_trait::async_trait;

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
/// request extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentUser(pub User);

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
