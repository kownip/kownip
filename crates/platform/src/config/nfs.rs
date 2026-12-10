//! The settings of the NFS export and the library mount.

/// Whether the export is on.
pub const ENABLED_KEY: &str = "KOWNIP_EXPORT_NFS_ENABLED";
/// The port on `127.0.0.1`.
pub const PORT_KEY: &str = "KOWNIP_EXPORT_NFS_PORT";
/// The access key whose user's libraries a mount shows.
pub const MOUNT_KEY_KEY: &str = "KOWNIP_EXPORT_MOUNT_KEY";
/// The folder to mount the library at; empty for no mount.
pub const PATH_KEY: &str = "KOWNIP_EXPORT_MOUNT_PATH";
/// The default port: not one of moss's (8080), kow's (5174), the site's
/// (5175) or the metadata stub's (18090), and not a well-known one.
pub const DEFAULT_PORT: u16 = 11111;
