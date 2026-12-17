//! Watch Together metrics for `/metrics`: drift telemetry and the room and device
//! counts. The state is always tracked; it is exported once
//! [`Metrics::register`] has run.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use moss_platform::metrics::{Gauge, Histogram, Registry};

/// Upper bounds of `kownip_watch_together_drift_ms`.
pub const DRIFT_BUCKETS_MS: [f64; 8] = [25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2000.0, 5000.0];

struct Exported {
    drift: Arc<Histogram>,
    rooms: Arc<Gauge>,
    devices: Arc<Gauge>,
}

#[derive(Default)]
struct Counts {
    rooms: i64,
    /// Connected devices by room.
    devices: HashMap<String, i64>,
}

impl Counts {
    fn device_total(&self) -> i64 {
        self.devices.values().sum()
    }
}

/// What the rooms report. Shared by every room actor.
#[derive(Default)]
pub struct Metrics {
    exported: OnceLock<Exported>,
    counts: Mutex<Counts>,
}

impl Metrics {
    /// Registers the metrics and publishes the current counts.
    pub fn register(&self, registry: &Registry) {
        let drift = registry
            .new_histogram_vec(
                "kownip_watch_together_drift_ms",
                "How far a playing device's reported position is from the room's, in milliseconds (absolute).",
                &DRIFT_BUCKETS_MS,
                &[],
            )
            .with_label_values(&[]);
        let rooms = registry.new_gauge("kownip_watch_together_rooms", "Live Watch Together rooms.");
        let devices = registry.new_gauge(
            "kownip_watch_together_connected_devices",
            "Devices connected to Watch Together rooms.",
        );
        let counts = self.counts.lock().expect("lock");
        rooms.set(counts.rooms);
        devices.set(counts.device_total());
        let _ = self.exported.set(Exported {
            drift,
            rooms,
            devices,
        });
    }

    /// One drift sample: reported position minus the room's, in ms.
    pub fn observe_drift(&self, drift_ms: i64) {
        if let Some(e) = self.exported.get() {
            e.drift.observe(drift_ms.unsigned_abs() as f64);
        }
    }

    /// A room actor started.
    pub fn room_started(&self) {
        let mut counts = self.counts.lock().expect("lock");
        counts.rooms += 1;
        if let Some(e) = self.exported.get() {
            e.rooms.set(counts.rooms);
        }
    }

    /// A room actor stopped.
    pub fn room_stopped(&self, room_id: &str) {
        let mut counts = self.counts.lock().expect("lock");
        counts.rooms -= 1;
        counts.devices.remove(room_id);
        if let Some(e) = self.exported.get() {
            e.rooms.set(counts.rooms);
            e.devices.set(counts.device_total());
        }
    }

    /// The number of devices connected to a room now.
    pub fn set_devices(&self, room_id: &str, n: usize) {
        let mut counts = self.counts.lock().expect("lock");
        if n == 0 {
            counts.devices.remove(room_id);
        } else {
            counts.devices.insert(room_id.to_string(), n as i64);
        }
        if let Some(e) = self.exported.get() {
            e.devices.set(counts.device_total());
        }
    }
}
