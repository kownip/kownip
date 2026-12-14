//! Test fixtures for the tests in the crates above (moss's admin route
//! tests). Built for this crate's own tests and with the `testing` feature.

pub mod client_dependents;
pub mod usenet_health;

use moss_download::engine_usenet::{LayoutHeader, StoredLayout, UsenetRuntime};
use moss_platform::db::Db;
use moss_vodengine::storage::stream::OnDemand;

/// Makes catalog file `file_id` an on-demand Usenet file over `layout` (named
/// `name` in its post, of engine job `job`), as an import and its scan do:
/// keeps the post list in `usenet` and records the `stream_sources` row.
pub async fn usenet_stream(
    db: &Db,
    usenet: &UsenetRuntime,
    file_id: &str,
    layout: &StoredLayout,
    name: &str,
    job: Option<&str>,
) -> OnDemand {
    let stream = keep_layout(db, usenet, file_id, layout, name, job).await;
    moss_vodengine::storage::stream_sources::record(db, file_id, &stream, 1)
        .await
        .expect("record the stream");
    stream
}

/// Keeps `layout` in `usenet` as the post list of file `file_id`, as an import
/// does, without a catalog row; returns the file's stream.
pub async fn keep_layout(
    db: &Db,
    usenet: &UsenetRuntime,
    file_id: &str,
    layout: &StoredLayout,
    name: &str,
    job: Option<&str>,
) -> OnDemand {
    let header = LayoutHeader {
        database: crate::database_id::get(db).await.expect("database id"),
        file_id: file_id.to_string(),
        library_id: String::new(),
        library_root: String::new(),
        rel_path: String::new(),
        name: name.to_string(),
        size: layout.size(),
        job: job.map(str::to_string),
        layout_key: layout.key().to_string(),
        target: None,
    };
    usenet
        .store_layout(&header, layout)
        .expect("keep the post list");
    OnDemand::Usenet {
        file_id: file_id.to_string(),
        layout_key: layout.key().to_string(),
        size: layout.size(),
        name: name.to_string(),
        job: job.map(str::to_string),
    }
}
