//! Signing in to kownip with an account at an outside OpenID Connect
//! provider the server admin connects (Pocket ID, Authelia, Authentik,
//! Keycloak, a second moss): moss is the relying party. Design:
//! `docs/external-sign-in.md` (local note).
//!
//! No account is ever found, matched or linked by email: an outside account
//! signs in as a user only through a link, which the person makes while
//! signed in, or which a provider's rule for unknown accounts makes with a
//! new user.

pub mod fetch;
pub mod metadata;
pub mod store;
