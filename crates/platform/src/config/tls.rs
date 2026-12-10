//! The settings of HTTPS on a port of its own (moss's `tls` module serves it).

/// Turns HTTPS on.
pub const ON: &str = "KOWNIP_SERVER_TLS";
/// The HTTPS port.
pub const PORT: &str = "KOWNIP_SERVER_TLS_PORT";
/// The certificate file.
pub const CERT: &str = "KOWNIP_SERVER_TLS_CERT";
/// The private key file.
pub const KEY: &str = "KOWNIP_SERVER_TLS_KEY";
/// The HTTPS port when the setting is not set.
pub const DEFAULT_PORT: u16 = 8443;
