// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/src/tls.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::sync::Arc;

use rustls::crypto::aws_lc_rs;
use rustls::{ClientConfig, RootCertStore};

/// Verifies certificates against the webpki roots.
pub(crate) fn client_config() -> Result<ClientConfig, rustls::Error> {
    client_config_with(RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    })
}

/// Verifies certificates, and the host name in them, against `roots`. aws-lc-rs has
/// the fastest AES-GCM and ChaCha kernels available to rustls.
pub(super) fn client_config_with(roots: RootCertStore) -> Result<ClientConfig, rustls::Error> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth())
}
