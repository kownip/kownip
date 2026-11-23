//! The claims moss releases about a user, and the check that a client may
//! sign a user in. The sign-in flow and the admin preview share this code.

use serde_json::{Map, Value};

use super::clients::Client;
use crate::accounts::users;

/// A scope a client can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// `openid`: the user's id (`sub`).
    OpenId,
    /// `profile`: display name, username and last change.
    Profile,
    /// `email`: the email address and whether it is verified.
    Email,
    /// `groups`: the names of the user's roles.
    Groups,
}

impl Scope {
    /// The scope's name on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::OpenId => "openid",
            Scope::Profile => "profile",
            Scope::Email => "email",
            Scope::Groups => "groups",
        }
    }

    fn from_name(name: &str) -> Option<Scope> {
        [Scope::OpenId, Scope::Profile, Scope::Email, Scope::Groups]
            .into_iter()
            .find(|s| s.as_str() == name)
    }

    /// The scopes named in a space-separated list. Unknown names are
    /// ignored, order is kept and a repeat is dropped.
    pub fn parse_list(list: &str) -> Vec<Scope> {
        let mut out: Vec<Scope> = Vec::new();
        for scope in list.split_whitespace().filter_map(Scope::from_name) {
            if !out.contains(&scope) {
                out.push(scope);
            }
        }
        out
    }
}

/// The claims released to a client for `scopes`. `sub` is always there.
/// `email` and `email_verified` appear only when the user has an email.
pub fn user_claims(
    user: &users::User,
    role_names: &[String],
    scopes: &[Scope],
) -> Map<String, Value> {
    let mut claims = Map::new();
    claims.insert("sub".to_string(), Value::from(user.id.clone()));
    if scopes.contains(&Scope::Profile) {
        claims.insert("name".to_string(), Value::from(user.display_name.clone()));
        claims.insert(
            "preferred_username".to_string(),
            Value::from(user.username.clone()),
        );
        claims.insert(
            "updated_at".to_string(),
            Value::from(user.updated_at.0 / 1000),
        );
    }
    if scopes.contains(&Scope::Email) {
        if let Some(email) = &user.email {
            claims.insert("email".to_string(), Value::from(email.clone()));
            claims.insert(
                "email_verified".to_string(),
                Value::from(user.email_verified),
            );
        }
    }
    if scopes.contains(&Scope::Groups) {
        let mut groups = role_names.to_vec();
        groups.sort();
        claims.insert("groups".to_string(), Value::from(groups));
    }
    claims
}

/// Whether `user` may sign in to `client`: the account is enabled and the
/// client lists no roles or one of the user's roles (`user_role_ids`).
pub fn allowed(client: &Client, user: &users::User, user_role_ids: &[String]) -> bool {
    if user.disabled {
        return false;
    }
    client.role_ids.is_empty() || client.role_ids.iter().any(|r| user_role_ids.contains(r))
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod claims_tests;
