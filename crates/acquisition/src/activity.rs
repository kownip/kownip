//! What the download clients say about open grabs now. The download queue
//! and the title acquisition route both use it: each client is asked once,
//! and each grab is matched to its item by the client's id (case does not
//! matter).

use std::collections::HashMap;

use serde::Serialize;

use super::grab::GrabRecord;
use crate::clients::store::{Error as StoreError, Store as ClientStore};
use moss_download::{ClientKind, DownloadItem, ItemStatus};

/// What the client says about a grab now (the API's `DownloadLive`).
#[derive(Debug, Serialize)]
pub struct Live<'a> {
    status: ItemStatus,
    total_bytes: Option<u64>,
    remaining_bytes: Option<u64>,
    eta_seconds: Option<u64>,
    /// While `downloading`: bytes per second over the last few seconds.
    rate_bytes_per_second: Option<u64>,
    message: Option<&'a str>,
    seeding: bool,
    /// While `checking`: the step the engine is on, as a label.
    step: Option<&'a str>,
    /// While `checking`: how far the check got, 0 to 100.
    step_percent: Option<u8>,
}

impl<'a> Live<'a> {
    fn of(i: &'a DownloadItem) -> Live<'a> {
        Live {
            status: i.status,
            total_bytes: i.total_bytes,
            remaining_bytes: i.remaining_bytes,
            eta_seconds: i.eta.map(|d| d.as_secs()),
            rate_bytes_per_second: i.rate.filter(|_| i.status == ItemStatus::Downloading),
            message: i.message.as_deref(),
            seeding: i.seeding,
            step: i.step.as_deref(),
            step_percent: i.step_percent,
        }
    }
}

/// One client's answer: its kind and its items, or why it could not be
/// asked. The kind is `None` when the client was deleted.
struct Answer {
    kind: Option<ClientKind>,
    items: Result<Vec<DownloadItem>, String>,
}

/// The clients' answers for a set of grabs, by client and the category the
/// grabs were sent with.
#[derive(Default)]
pub struct Activity {
    answers: HashMap<(String, Option<String>), Answer>,
}

/// One grab as its client sees it.
pub struct Look<'a> {
    /// `None` when the client could not be asked or does not list it.
    pub live: Option<Live<'a>>,
    /// Why the client could not be asked.
    pub client_error: Option<String>,
    /// Whether an administrator can pause and resume the grab: its client
    /// still exists and its kind can pause.
    pub can_pause: bool,
}

impl Activity {
    /// Asks each client of `grabs` once for its items. A store failure is
    /// an error; a client failure is kept for its grabs.
    pub async fn ask<'g>(
        clients: &ClientStore,
        http: &reqwest::Client,
        usenet: Option<&std::sync::Arc<moss_download::engine_usenet::UsenetRuntime>>,
        grabs: impl IntoIterator<Item = &'g GrabRecord>,
    ) -> Result<Activity, StoreError> {
        let mut answers: HashMap<(String, Option<String>), Answer> = HashMap::new();
        for g in grabs {
            let Some(client_id) = g.client_id.as_deref() else {
                continue;
            };
            let key = (client_id.to_string(), g.category.clone());
            if answers.contains_key(&key) {
                continue;
            }
            let answer = match clients.get_client(client_id).await {
                Ok(stored) => {
                    let kind = stored.settings.client_kind();
                    let adapter = moss_download::build_with(
                        kind,
                        g.connection(&stored),
                        http.clone(),
                        usenet,
                    );
                    Answer {
                        kind: Some(kind),
                        items: adapter.items().await.map_err(|e| e.to_string()),
                    }
                }
                Err(StoreError::NotFound) => Answer {
                    kind: None,
                    items: Err("the download client was deleted".into()),
                },
                Err(e) => return Err(e),
            };
            answers.insert(key, answer);
        }
        Ok(Activity { answers })
    }

    /// What the client of `g` says about it.
    pub fn look(&self, g: &GrabRecord) -> Look<'_> {
        let answer = g
            .client_id
            .as_ref()
            .and_then(|c| self.answers.get(&(c.clone(), g.category.clone())));
        let Some(answer) = answer else {
            return Look {
                live: None,
                client_error: Some("the grab has no download client".into()),
                can_pause: false,
            };
        };
        let can_pause = answer.kind.is_some_and(ClientKind::can_pause);
        match &answer.items {
            Ok(items) => Look {
                live: items
                    .iter()
                    .find(|i| i.id.eq_ignore_ascii_case(&g.client_item_id))
                    .map(Live::of),
                client_error: None,
                can_pause,
            },
            Err(e) => Look {
                live: None,
                client_error: Some(e.clone()),
                can_pause,
            },
        }
    }
}
