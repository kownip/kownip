//! NZBGet, through its JSON-RPC API (`/jsonrpc`, HTTP basic auth). Written
//! from the public API docs (nzbget.com/documentation, "API").

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Value};

use super::{
    ClientKind, ClientStatus, Connection, DownloadClient, DownloadItem, Error, Grab, GrabSource,
    ItemStatus,
};

const MIB: f64 = 1024.0 * 1024.0;

/// An NZBGet server.
pub struct Nzbget {
    connection: Connection,
    http: reqwest::Client,
}

impl Nzbget {
    /// An adapter for the server at `connection`.
    pub fn new(connection: Connection, http: reqwest::Client) -> Nzbget {
        Nzbget { connection, http }
    }

    /// Runs `command` on the queue group `id`. NZBGet answers false when
    /// the queue has no such group.
    async fn edit_group(&self, command: &str, id: &str) -> Result<(), Error> {
        let missing = || Error::Refused(format!("NZBGet has no download {id} in its queue"));
        let n = id.parse::<i64>().map_err(|_| missing())?;
        // editqueue(Command, Param, IDs).
        match self.call("editqueue", json!([command, "", [n]])).await? {
            Value::Bool(false) => Err(missing()),
            _ => Ok(()),
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, Error> {
        let url = format!("{}/jsonrpc", self.connection.base_url());
        let body = json!({ "version": "1.1", "id": 1, "method": method, "params": params });
        let response = self
            .http
            .post(url)
            .basic_auth(
                &self.connection.username,
                Some(self.connection.secret.reveal()),
            )
            .json(&body)
            .send()
            .await
            .map_err(Error::from_reqwest)?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(Error::Auth);
        }
        if !status.is_success() {
            return Err(Error::Http(status.as_u16()));
        }
        let value: Value = response
            .json()
            .await
            .map_err(|e| Error::Answer(format!("not JSON: {}", e.without_url())))?;
        if let Some(err) = value.get("error").filter(|e| !e.is_null()) {
            let message = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("NZBGet refused the call");
            return Err(Error::Refused(message.to_string()));
        }
        value
            .get("result")
            .cloned()
            .ok_or_else(|| Error::Answer("no result in the answer".into()))
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A size in bytes from NZBGet's `<name>Lo` / `<name>Hi` pair, else `<name>MB`.
fn size(v: &Value, name: &str) -> Option<u64> {
    let lo = v.get(format!("{name}Lo")).and_then(Value::as_u64);
    let hi = v.get(format!("{name}Hi")).and_then(Value::as_u64);
    match (lo, hi) {
        (Some(lo), Some(hi)) => Some((hi << 32) | lo),
        _ => v
            .get(format!("{name}MB"))
            .and_then(Value::as_f64)
            .map(|mb| (mb * MIB) as u64),
    }
}

fn queue_item(g: &Value) -> Option<DownloadItem> {
    let id = g.get("NZBID").and_then(Value::as_i64)?.to_string();
    let raw = g.get("Status").and_then(Value::as_str).unwrap_or("");
    let status = match raw {
        "QUEUED" => ItemStatus::Queued,
        "PAUSED" => ItemStatus::Paused,
        // DOWNLOADING, FETCHING and the post-processing steps.
        _ => ItemStatus::Downloading,
    };
    Some(DownloadItem {
        id,
        title: text(g.get("NZBName")).unwrap_or_default(),
        category: text(g.get("Category")).unwrap_or_default(),
        status,
        total_bytes: size(g, "FileSize"),
        remaining_bytes: size(g, "RemainingSize"),
        eta: None,
        // NZBGet gives one rate for the whole server (`status`), none per
        // group.
        rate: None,
        output_path: None,
        message: None,
        seeding: false,
        step: None,
        step_percent: None,
        finished_at: None,
        retryable: false,
    })
}

fn history_item(h: &Value) -> Option<DownloadItem> {
    let id = h.get("NZBID").and_then(Value::as_i64)?.to_string();
    let raw = h.get("Status").and_then(Value::as_str).unwrap_or("");
    let (status, message) = if raw.starts_with("SUCCESS") || raw == "WARNING/SCRIPT" {
        (ItemStatus::Completed, None)
    } else if raw.starts_with("DELETED") {
        (
            ItemStatus::Failed,
            Some(format!("NZBGet deleted the download ({raw})")),
        )
    } else {
        (ItemStatus::Failed, Some(format!("NZBGet reports {raw}")))
    };
    let output_path = text(h.get("FinalDir")).or_else(|| text(h.get("DestDir")));
    Some(DownloadItem {
        id,
        title: text(h.get("Name")).unwrap_or_default(),
        category: text(h.get("Category")).unwrap_or_default(),
        status,
        total_bytes: size(h, "FileSize"),
        remaining_bytes: (status == ItemStatus::Completed).then_some(0),
        eta: None,
        rate: None,
        output_path,
        message,
        seeding: false,
        step: None,
        step_percent: None,
        finished_at: None,
        retryable: false,
    })
}

/// The folder of `category` in NZBGet's `config` answer: its own DestDir,
/// else the main DestDir (with `${MainDir}` filled in).
fn category_dir(config: &Value, category: &str) -> Option<String> {
    let entries = config.as_array()?;
    let get = |name: &str| {
        entries
            .iter()
            .find(|e| e.get("Name").and_then(Value::as_str) == Some(name))
            .and_then(|e| text(e.get("Value")))
    };
    let main = get("MainDir").unwrap_or_default();
    let fill = |s: String| s.replace("${MainDir}", &main);
    let mut n = 1;
    while let Some(name) = get(&format!("Category{n}.Name")) {
        if name.eq_ignore_ascii_case(category) {
            if let Some(dir) = get(&format!("Category{n}.DestDir")) {
                return Some(fill(dir));
            }
            break;
        }
        n += 1;
    }
    get("DestDir").map(fill)
}

#[async_trait]
impl DownloadClient for Nzbget {
    fn kind(&self) -> ClientKind {
        ClientKind::Nzbget
    }

    async fn test(&self) -> Result<ClientStatus, Error> {
        let version = self.call("version", json!([])).await?;
        let version = version
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| Error::Answer("no version in the answer".into()))?;
        let config = self.call("config", json!([])).await?;
        Ok(ClientStatus {
            version,
            output_dirs: category_dir(&config, self.connection.category())
                .into_iter()
                .collect(),
        })
    }

    async fn add(&self, grab: &Grab) -> Result<String, Error> {
        let (file_name, content) = match &grab.source {
            GrabSource::File { file_name, bytes } => (
                file_name.clone(),
                base64::engine::general_purpose::STANDARD.encode(bytes),
            ),
            GrabSource::Url(url) => (format!("{}.nzb", grab.name), url.clone()),
            GrabSource::Magnet(_) => {
                return Err(Error::Refused("NZBGet cannot add a magnet link".into()))
            }
        };
        // append(NZBFilename, Content, Category, Priority, AddToTop,
        // AddPaused, DupeKey, DupeScore, DupeMode, PPParameters)
        let id = self
            .call(
                "append",
                json!([
                    file_name,
                    content,
                    self.connection.category(),
                    0,
                    false,
                    false,
                    "",
                    0,
                    "SCORE",
                    []
                ]),
            )
            .await?;
        match id.as_i64() {
            Some(n) if n > 0 => Ok(n.to_string()),
            _ => Err(Error::Refused("NZBGet did not add the NZB".into())),
        }
    }

    async fn items(&self) -> Result<Vec<DownloadItem>, Error> {
        let category = self.connection.category();
        let groups = self.call("listgroups", json!([0])).await?;
        let history = self.call("history", json!([false])).await?;
        let mut items: Vec<DownloadItem> = groups
            .as_array()
            .map(|g| g.iter().filter_map(queue_item).collect())
            .unwrap_or_default();
        if let Some(h) = history.as_array() {
            items.extend(h.iter().filter_map(history_item));
        }
        items.retain(|i| i.category.eq_ignore_ascii_case(category));
        Ok(items)
    }

    async fn remove(&self, id: &str, delete_data: bool) -> Result<(), Error> {
        let Ok(n) = id.parse::<i64>() else {
            return Ok(());
        };
        let (queue_cmd, history_cmd) = if delete_data {
            ("GroupFinalDelete", "HistoryFinalDelete")
        } else {
            ("GroupDelete", "HistoryDelete")
        };
        // editqueue(Command, Param, IDs); a missing id answers false.
        self.call("editqueue", json!([queue_cmd, "", [n]])).await?;
        self.call("editqueue", json!([history_cmd, "", [n]]))
            .await?;
        Ok(())
    }

    async fn pause(&self, id: &str) -> Result<(), Error> {
        self.edit_group("GroupPause", id).await
    }

    async fn resume(&self, id: &str) -> Result<(), Error> {
        self.edit_group("GroupResume", id).await
    }
}
