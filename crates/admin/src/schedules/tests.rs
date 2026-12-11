use super::*;
use moss_platform::schedule::Schedule as Plan;
use moss_platform::timestamp::{Duration, HOUR};

/// A timestamp `n` seconds after the epoch (a `Timestamp` counts milliseconds).
fn ts(n: i64) -> Timestamp {
    Timestamp(n * 1000)
}

fn lib(id: &str, name: &str, interval_s: i64, last: Timestamp) -> Library {
    Library {
        id: id.to_string(),
        name: name.to_string(),
        scan_interval_s: interval_s,
        last_scan_at: last,
        ..Library::default()
    }
}

struct Libs(Vec<Library>);

#[async_trait::async_trait]
impl LibraryLister for Libs {
    async fn list_libraries(&self) -> moss_catalog::Result<Vec<Library>> {
        Ok(self.0.clone())
    }
}

#[tokio::test]
async fn items_list_server_timers_then_libraries_by_name() {
    let reg = Arc::new(Registry::with_clock(Arc::new(|| ts(50))));
    reg.register(
        "metadata.sweep",
        "Sweep",
        &Plan::Every(Duration(24 * HOUR.0)),
        false,
    );
    reg.register(
        "metadata.changes",
        "Changes",
        &Plan::Every(Duration(24 * HOUR.0)),
        true,
    );
    let libs = Libs(vec![
        lib("b", "Shows", 0, Timestamp(0)),
        lib("a", "Films", 60, Timestamp(0)),
    ]);
    let h = Handler::new(reg, Arc::new(libs));
    let ids: Vec<String> = h
        .items()
        .await
        .expect("items")
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(
        ids,
        ["metadata.changes", "metadata.sweep", "scan.a", "scan.b"]
    );
}
