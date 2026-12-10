//! The title history rows of a grab: sent, failed, not imported. A write
//! never fails the action it records (see [`crate::catalog::history`]).

use serde_json::{json, Map, Value as Json};

use super::grab::GrabRecord;
use crate::catalog::history::{event, targets, write, Entry};
use crate::platform::db::Db;

/// Writes `event` for every title row the grab's target names.
async fn for_grab(db: &Db, grab: &GrabRecord, event: &'static str, data: Json) {
    let Some(target) = &grab.target else {
        return;
    };
    let titles = match targets(db, target).await {
        Ok(titles) => titles,
        Err(e) => {
            tracing::warn!(grab = %grab.id, error = %e, "history: cannot find the grab's title");
            return;
        }
    };
    let entries: Vec<Entry> = titles
        .into_iter()
        .map(|title| Entry {
            title,
            event,
            source_title: Some(grab.release_title.clone()),
            quality: grab.quality.clone(),
            grab_id: Some(grab.id.clone()),
            data: data.clone(),
        })
        .collect();
    write(db, &entries).await;
}

/// `grabbed`: `grab` was sent to its client. `indexer` is the indexer's name
/// when it is known; `manual` when an administrator picked the release.
pub async fn grabbed(db: &Db, grab: &GrabRecord, indexer: Option<&str>, manual: bool) {
    let mut data = Map::new();
    data.insert("indexer".into(), json!(indexer));
    data.insert("indexer_id".into(), json!(grab.indexer_id));
    data.insert("client".into(), json!(grab.client_name));
    data.insert("size".into(), json!(grab.size));
    data.insert("guid".into(), json!(grab.guid));
    if manual {
        data.insert("manual".into(), json!(true));
    }
    for_grab(db, grab, event::GRABBED, Json::Object(data)).await;
}

/// `download_failed`: `grab` failed for `reason`; `manual` when an
/// administrator marked it failed.
pub async fn download_failed(db: &Db, grab: &GrabRecord, reason: &str, manual: bool) {
    let mut data = Map::new();
    data.insert("reason".into(), json!(reason));
    if manual {
        data.insert("manual".into(), json!(true));
    }
    for_grab(db, grab, event::DOWNLOAD_FAILED, Json::Object(data)).await;
}

/// `import_failed`: the finished download of `grab` could not be imported
/// for `reason`.
pub async fn import_failed(db: &Db, grab: &GrabRecord, reason: &str) {
    let data = json!({ "reason": reason });
    for_grab(db, grab, event::IMPORT_FAILED, data).await;
}
