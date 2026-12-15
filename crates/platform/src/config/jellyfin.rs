//! The settings of the listener for Jellyfin apps.

/// Whether the listener is on.
pub const ENABLED_KEY: &str = "KOWNIP_EXPORT_JELLYFIN_ENABLED";
/// The port it listens on.
pub const PORT_KEY: &str = "KOWNIP_EXPORT_JELLYFIN_PORT";
/// The default port: the port of a Jellyfin server, which the apps try first.
pub const DEFAULT_PORT: u16 = 8096;
