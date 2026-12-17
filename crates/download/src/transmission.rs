//! Transmission, through its RPC (`/transmission/rpc`, HTTP basic auth and
//! the `X-Transmission-Session-Id` handshake). Written from the public RPC
//! spec (transmission `docs/rpc-spec.md`).
//!
//! Transmission has no categories: moss files its torrents under a sub-folder
//! named after the category in the default download folder, and lists only
//! torrents in it, as Sonarr does.

use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use super::{
    info_hash_of_file, info_hash_of_magnet, ClientKind, ClientStatus, Connection, DownloadClient,
    DownloadItem, Error, Grab, GrabSource, ItemStatus,
};

const SESSION_HEADER: &str = "X-Transmission-Session-Id";

/// A Transmission daemon.
pub struct Transmission {
    connection: Connection,
    http: reqwest::Client,
    session: Mutex<String>,
}

impl Transmission {
    /// An adapter for the daemon at `connection`.
    pub fn new(connection: Connection, http: reqwest::Client) -> Transmission {
        Transmission {
            connection,
            http,
            session: Mutex::new(String::new()),
        }
    }

    fn url(&self) -> String {
        let base = self.connection.base_url();
        if self.connection.url_base.trim().trim_matches('/').is_empty() {
            format!("{base}/transmission/rpc")
        } else {
            format!("{base}/rpc")
        }
    }

    async fn call(&self, method: &str, arguments: Value) -> Result<Value, Error> {
        let body = json!({ "method": method, "arguments": arguments });
        let mut retried = false;
        loop {
            let session = self.session.lock().await.clone();
            let mut request = self.http.post(self.url()).json(&body);
            if !self.connection.username.is_empty() || self.connection.secret.is_set() {
                request = request.basic_auth(
                    &self.connection.username,
                    Some(self.connection.secret.reveal()),
                );
            }
            if !session.is_empty() {
                request = request.header(SESSION_HEADER, session);
            }
            let response = request.send().await.map_err(Error::from_reqwest)?;
            let status = response.status();
            if status == reqwest::StatusCode::CONFLICT && !retried {
                // The handshake: take the session id and send again.
                let id = response
                    .headers()
                    .get(SESSION_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                *self.session.lock().await = id;
                retried = true;
                continue;
            }
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                return Err(Error::Auth);
            }
            if !status.is_success() {
                return Err(Error::Http(status.as_u16()));
            }
            let value: Value = response
                .json()
                .await
                .map_err(|e| Error::Answer(format!("not JSON: {}", e.without_url())))?;
            let result = value.get("result").and_then(Value::as_str).unwrap_or("");
            if result != "success" {
                return Err(Error::Refused(if result.is_empty() {
                    "Transmission refused the call".to_string()
                } else {
                    result.to_string()
                }));
            }
            return Ok(value.get("arguments").cloned().unwrap_or(Value::Null));
        }
    }

    async fn default_dir(&self) -> Result<String, Error> {
        let session = self.call("session-get", json!({})).await?;
        session
            .get("download-dir")
            .and_then(Value::as_str)
            .map(|d| d.trim_end_matches(['/', '\\']).to_string())
            .ok_or_else(|| Error::Answer("no download-dir in the answer".into()))
    }

    async fn category_dir(&self) -> Result<String, Error> {
        Ok(format!(
            "{}/{}",
            self.default_dir().await?,
            self.connection.category()
        ))
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn item(t: &Value) -> Option<DownloadItem> {
    let id = text(t.get("hashString"))?.to_ascii_lowercase();
    let code = t.get("status").and_then(Value::as_i64).unwrap_or(-1);
    let done = t.get("percentDone").and_then(Value::as_f64).unwrap_or(0.0) >= 1.0
        || t.get("isFinished")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let error = t.get("error").and_then(Value::as_i64).unwrap_or(0);
    let error_text = text(t.get("errorString"));
    let (status, seeding) = match code {
        0 if done => (ItemStatus::Completed, false),
        0 => (ItemStatus::Paused, false),
        1..=3 => (ItemStatus::Queued, false),
        4 => (ItemStatus::Downloading, false),
        5 | 6 => (ItemStatus::Completed, true),
        _ => (ItemStatus::Downloading, false),
    };
    let (status, message) = if error != 0 && status != ItemStatus::Completed {
        (
            ItemStatus::Warning,
            error_text.or(Some("Transmission reports an error".into())),
        )
    } else {
        (status, None)
    };
    let dir = text(t.get("downloadDir")).unwrap_or_default();
    let name = text(t.get("name")).unwrap_or_default();
    Some(DownloadItem {
        id,
        title: name.clone(),
        category: dir
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_string(),
        status,
        total_bytes: t.get("totalSize").and_then(Value::as_u64),
        remaining_bytes: t.get("leftUntilDone").and_then(Value::as_u64),
        eta: t
            .get("eta")
            .and_then(Value::as_i64)
            .filter(|&e| e > 0)
            .map(|e| Duration::from_secs(e as u64)),
        rate: (status == ItemStatus::Downloading)
            .then(|| t.get("rateDownload").and_then(Value::as_u64))
            .flatten(),
        output_path: (!dir.is_empty() && !name.is_empty())
            .then(|| format!("{}/{name}", dir.trim_end_matches(['/', '\\']))),
        message,
        seeding,
        step: None,
        step_percent: None,
        finished_at: None,
        retryable: false,
    })
}

#[async_trait]
impl DownloadClient for Transmission {
    fn kind(&self) -> ClientKind {
        ClientKind::Transmission
    }

    async fn test(&self) -> Result<ClientStatus, Error> {
        let session = self.call("session-get", json!({})).await?;
        let version = text(session.get("version"))
            .ok_or_else(|| Error::Answer("no version in the answer".into()))?;
        let dir = session
            .get("download-dir")
            .and_then(Value::as_str)
            .map(|d| {
                format!(
                    "{}/{}",
                    d.trim_end_matches(['/', '\\']),
                    self.connection.category()
                )
            });
        Ok(ClientStatus {
            version,
            output_dirs: dir.into_iter().collect(),
        })
    }

    async fn add(&self, grab: &Grab) -> Result<String, Error> {
        let dir = self.category_dir().await?;
        let (hash, mut args) = match &grab.source {
            GrabSource::Magnet(m) => (
                info_hash_of_magnet(m).or_else(|| grab.info_hash.clone()),
                json!({ "filename": m }),
            ),
            GrabSource::Url(u) => (grab.info_hash.clone(), json!({ "filename": u })),
            GrabSource::File { bytes, .. } => (
                info_hash_of_file(bytes).or_else(|| grab.info_hash.clone()),
                json!({ "metainfo": base64::engine::general_purpose::STANDARD.encode(bytes) }),
            ),
        };
        args["download-dir"] = json!(dir);
        let answer = self.call("torrent-add", args).await?;
        let added = answer
            .get("torrent-added")
            .or_else(|| answer.get("torrent-duplicate"));
        let from_answer = added.and_then(|t| text(t.get("hashString")));
        from_answer
            .or(hash)
            .map(|h| h.to_ascii_lowercase())
            .ok_or_else(|| Error::Refused("Transmission did not say which torrent it added".into()))
    }

    async fn items(&self) -> Result<Vec<DownloadItem>, Error> {
        let category = self.connection.category();
        let answer = self
            .call(
                "torrent-get",
                json!({ "fields": [
                    "hashString", "name", "downloadDir", "totalSize", "leftUntilDone", "eta",
                    "status", "error", "errorString", "isFinished", "percentDone", "rateDownload"
                ] }),
            )
            .await?;
        let list = answer
            .get("torrents")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::Answer("no torrent list in the answer".into()))?;
        Ok(list
            .iter()
            .filter_map(item)
            .filter(|i| i.category == category)
            .collect())
    }

    async fn remove(&self, id: &str, delete_data: bool) -> Result<(), Error> {
        self.call(
            "torrent-remove",
            json!({ "ids": [id.to_ascii_lowercase()], "delete-local-data": delete_data }),
        )
        .await?;
        Ok(())
    }

    async fn pause(&self, id: &str) -> Result<(), Error> {
        // An unknown hash is not an error (the RPC does not tell).
        self.call("torrent-stop", json!({ "ids": [id.to_ascii_lowercase()] }))
            .await?;
        Ok(())
    }

    async fn resume(&self, id: &str) -> Result<(), Error> {
        self.call("torrent-start", json!({ "ids": [id.to_ascii_lowercase()] }))
            .await?;
        Ok(())
    }
}
