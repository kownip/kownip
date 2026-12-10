//! The software authenticator and origin the passkey tests use, for the tests
//! of this crate and of the crates above it (feature `testing`).

use webauthn_authenticator_rs::softpasskey::SoftPasskey;

/// The origin the test passkeys are bound to.
pub const ORIGIN: &str = "https://media.example.com";

/// A software authenticator that plays the browser.
pub fn soft() -> SoftPasskey {
    SoftPasskey::new(true)
}
