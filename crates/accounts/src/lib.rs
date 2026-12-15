//! Accounts: local users, their credentials, sign-in sessions, grants and
//! per-user preferences. Port of `internal/accounts`.
#![deny(unsafe_code)]

pub mod access;
pub mod auth;
pub mod codes;
pub mod devicesignin;
pub mod external;
pub mod logincodes;
pub mod oidc;
pub mod passkeys;
pub mod permissions;
pub mod preferences;
pub mod signin;
pub mod users;
pub mod ways_in;
pub mod ws;
