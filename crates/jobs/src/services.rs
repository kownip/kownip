//! The state of the services that listen or mount, and are on or off: the
//! NFS export, the library mount and the listener for Jellyfin apps.
//!
//! They run no timed work, so they are not in the schedules
//! ([`crate::schedules`]). Each service reports its state here, and
//! `GET /api/v1/admin/services` reads it.

use std::sync::Mutex;

use serde::Serialize;

use moss_platform::timestamp::Timestamp;

/// The state of the library mount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MountStatus {
    /// `off`, `mounting`, `mounted`, `error` or `unsupported`.
    pub state: MountState,
    /// The folder it is mounted at, or would be; null when no folder is set
    /// or the export is off.
    pub path: Option<String>,
    /// When it entered this state.
    pub since: Timestamp,
    /// Why it is in `error` or `unsupported`; null in the other states.
    pub error: Option<String>,
    /// Something to know about the working mount, such as that only the
    /// user moss runs as can read it; null when there is nothing, and in
    /// the states other than `mounted`.
    pub note: Option<String>,
    /// The last error since moss started, also after a recovery; null when
    /// there was none.
    pub last_error: Option<String>,
    /// When the last error happened.
    pub last_error_at: Option<Timestamp>,
}

/// What the library mount is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MountState {
    /// No folder is set, or the export is off: nothing is mounted.
    Off,
    /// The first mount is being made.
    Mounting,
    /// Mounted, and the last health check passed.
    Mounted,
    /// Not mounted, or not answering; it is retried with backoff.
    Error,
    /// This platform, or this build, cannot mount.
    Unsupported,
}

/// The state of a listening server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ListenerStatus {
    /// Whether it accepts connections now.
    pub listening: bool,
    /// The port it listens on, or would when turned on.
    pub port: u16,
    /// Why it is not listening although it is turned on (the port is
    /// taken, the listener failed); null otherwise.
    pub error: Option<String>,
}

/// The state of every service. A service that has not reported is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ServicesState {
    /// The NFS export.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nfs: Option<ListenerStatus>,
    /// The library mount.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount: Option<MountStatus>,
    /// The listener for Jellyfin apps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jellyfin: Option<ListenerStatus>,
}

/// Where the services report their state.
#[derive(Default)]
pub struct Services {
    state: Mutex<ServicesState>,
}

impl Services {
    /// A registry in which no service has reported.
    pub fn new() -> Services {
        Services::default()
    }

    /// Records the state of the NFS export.
    pub fn set_nfs(&self, status: ListenerStatus) {
        self.state.lock().expect("services").nfs = Some(status);
    }

    /// Records the state of the library mount.
    pub fn set_mount(&self, status: MountStatus) {
        self.state.lock().expect("services").mount = Some(status);
    }

    /// Records the state of the listener for Jellyfin apps.
    pub fn set_jellyfin(&self, status: ListenerStatus) {
        self.state.lock().expect("services").jellyfin = Some(status);
    }

    /// The state of every service now.
    pub fn snapshot(&self) -> ServicesState {
        self.state.lock().expect("services").clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listener(port: u16) -> ListenerStatus {
        ListenerStatus {
            listening: true,
            port,
            error: None,
        }
    }

    #[test]
    fn a_service_that_has_not_reported_is_absent() {
        let services = Services::new();
        assert_eq!(services.snapshot(), ServicesState::default());
        let json = serde_json::to_value(services.snapshot()).expect("json");
        assert_eq!(json, serde_json::json!({}));
    }

    #[test]
    fn each_service_keeps_its_own_state() {
        let services = Services::new();
        services.set_nfs(listener(11111));
        services.set_jellyfin(listener(8096));
        let state = services.snapshot();
        assert_eq!(state.nfs.map(|s| s.port), Some(11111));
        assert_eq!(state.jellyfin.map(|s| s.port), Some(8096));
        assert!(state.mount.is_none());
        services.set_nfs(ListenerStatus {
            listening: false,
            port: 11112,
            error: Some("taken".to_string()),
        });
        let nfs = services.snapshot().nfs.expect("nfs");
        assert_eq!((nfs.listening, nfs.port), (false, 11112));
    }

    #[test]
    fn the_answer_has_one_key_per_service() {
        let services = Services::new();
        services.set_nfs(listener(1));
        services.set_mount(MountStatus {
            state: MountState::Off,
            path: None,
            since: Timestamp(0),
            error: None,
            note: None,
            last_error: None,
            last_error_at: None,
        });
        services.set_jellyfin(listener(2));
        let json = serde_json::to_value(services.snapshot()).expect("json");
        let mut keys: Vec<&str> = json
            .as_object()
            .expect("object")
            .keys()
            .map(|k| k.as_str())
            .collect();
        keys.sort();
        assert_eq!(keys, ["jellyfin", "mount", "nfs"]);
        assert_eq!(json["mount"]["state"], "off");
    }
}
