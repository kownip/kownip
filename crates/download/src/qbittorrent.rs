//! qBittorrent, through Web API v2 (`/api/v2/...`). Written from the public
//! API docs (github.com/qbittorrent/qBittorrent/wiki, "WebUI API").
//!
//! The API signs in with a form post and a `SID` cookie. A 403 on a later call
//! means the session ended: the adapter signs in again once and retries.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Mutex;

use super::{
    info_hash_of_file, info_hash_of_magnet, ClientKind, ClientStatus, Connection, DownloadClient,
    DownloadItem, Error, Grab, GrabSource, ItemStatus,
};

/// A qBittorrent server.
pub struct Qbittorrent {
    connection: Connection,
    http: reqwest::Client,
    /// The `SID=...` cookie of the current session.
    cookie: Mutex<Option<String>>,
}

/// A request to send, built again for a retry.
enum Body {
    None,
    Form(Vec<(String, String)>),
    Multipart(Vec<(String, String)>, Option<(String, Vec<u8>)>),
}

impl Qbittorrent {
    /// An adapter for the server at `connection`.
    pub fn new(connection: Connection, http: reqwest::Client) -> Qbittorrent {
        Qbittorrent {
            connection,
            http,
            cookie: Mutex::new(None),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/v2/{path}", self.connection.base_url())
    }

    /// Signs in and keeps the session cookie.
    async fn login(&self) -> Result<String, Error> {
        let form = [
            ("username", self.connection.username.as_str()),
            ("password", self.connection.secret.reveal()),
        ];
        let response = self
            .http
            .post(self.url("auth/login"))
            // qBittorrent checks the Referer against its own address (CSRF).
            .header(reqwest::header::REFERER, self.connection.base_url())
            .form(&form)
            .send()
            .await
            .map_err(Error::from_reqwest)?;
        let status = response.status();
        if status == reqwest::StatusCode::FORBIDDEN {
            // Too many failed sign-ins: the address is banned for a while.
            return Err(Error::Auth);
        }
        if !status.is_success() {
            return Err(Error::Http(status.as_u16()));
        }
        let cookie = response
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(|v| {
                let pair = v.split(';').next()?.trim();
                pair.starts_with("SID=").then(|| pair.to_string())
            });
        let text = response.text().await.map_err(Error::from_reqwest)?;
        match (text.trim(), cookie) {
            ("Fails.", _) => Err(Error::Auth),
            (_, Some(cookie)) => Ok(cookie),
            // No cookie: the server lets this address in without a sign-in
            // (local or whitelisted). Calls work without one.
            ("Ok.", None) => Ok(String::new()),
            (other, None) => Err(Error::Answer(format!("sign-in answered {other:?}"))),
        }
    }

    async fn session(&self, renew: bool) -> Result<String, Error> {
        let mut cookie = self.cookie.lock().await;
        if renew || cookie.is_none() {
            *cookie = Some(self.login().await?);
        }
        Ok(cookie.clone().unwrap_or_default())
    }

    async fn send_once(
        &self,
        get: bool,
        path: &str,
        query: &[(&str, &str)],
        body: &Body,
        cookie: &str,
    ) -> Result<reqwest::Response, Error> {
        let url = self.url(path);
        let mut request = if get {
            self.http.get(url)
        } else {
            self.http.post(url)
        };
        request = request
            .query(query)
            .header(reqwest::header::REFERER, self.connection.base_url());
        if !cookie.is_empty() {
            request = request.header(reqwest::header::COOKIE, cookie);
        }
        request = match body {
            Body::None => request,
            Body::Form(fields) => request.form(fields),
            Body::Multipart(fields, file) => {
                let mut form = reqwest::multipart::Form::new();
                for (k, v) in fields {
                    form = form.text(k.clone(), v.clone());
                }
                if let Some((name, bytes)) = file {
                    let part = reqwest::multipart::Part::bytes(bytes.clone())
                        .file_name(name.clone())
                        .mime_str("application/x-bittorrent")
                        .map_err(Error::from_reqwest)?;
                    form = form.part("torrents", part);
                }
                request.multipart(form)
            }
        };
        request.send().await.map_err(Error::from_reqwest)
    }

    /// Sends a call with the session, signing in again once on a 403.
    async fn call(
        &self,
        get: bool,
        path: &str,
        query: &[(&str, &str)],
        body: Body,
    ) -> Result<String, Error> {
        let mut renew = false;
        loop {
            let cookie = self.session(renew).await?;
            let response = self.send_once(get, path, query, &body, &cookie).await?;
            let status = response.status();
            if status == reqwest::StatusCode::FORBIDDEN {
                if renew {
                    return Err(Error::Auth);
                }
                renew = true;
                continue;
            }
            if !status.is_success() {
                return Err(Error::Http(status.as_u16()));
            }
            return response.text().await.map_err(Error::from_reqwest);
        }
    }

    async fn get_json(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, Error> {
        let text = self.call(true, path, query, Body::None).await?;
        serde_json::from_str(&text).map_err(|e| Error::Answer(format!("not JSON: {e}")))
    }

    /// Stops or starts a torrent. qBittorrent 5 names the calls `stop` and
    /// `start` (`path`); version 4 names them `pause` and `resume` (`old`)
    /// and answers 404 to the new names. An unknown hash is not an error
    /// (the API does not tell).
    async fn switch(&self, id: &str, path: &str, old: &str) -> Result<(), Error> {
        let form = || Body::Form(vec![("hashes".into(), id.to_ascii_lowercase())]);
        match self.call(false, path, &[], form()).await {
            Err(Error::Http(404)) => self.call(false, old, &[], form()).await.map(|_| ()),
            other => other.map(|_| ()),
        }
    }

    /// Creates moss's category when the client does not have it yet.
    async fn ensure_category(&self) -> Result<Value, Error> {
        let categories = self.get_json("torrents/categories", &[]).await?;
        let name = self.connection.category();
        if categories.get(name).is_none() {
            self.call(
                false,
                "torrents/createCategory",
                &[],
                Body::Form(vec![
                    ("category".into(), name.into()),
                    ("savePath".into(), String::new()),
                ]),
            )
            .await?;
        }
        Ok(categories)
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// qBittorrent's `eta` means "unknown" at 8640000 (100 days).
const ETA_UNKNOWN: u64 = 8_640_000;

fn item(t: &Value) -> Option<DownloadItem> {
    let id = text(t.get("hash"))?.to_ascii_lowercase();
    let state = t.get("state").and_then(Value::as_str).unwrap_or("");
    let (status, message, seeding) = match state {
        "error" => (
            ItemStatus::Warning,
            Some("qBittorrent reports an error".to_string()),
            false,
        ),
        "missingFiles" => (
            ItemStatus::Warning,
            Some("qBittorrent cannot find the files".to_string()),
            false,
        ),
        "stalledDL" => (
            ItemStatus::Warning,
            Some("the download is stalled with no connections".to_string()),
            false,
        ),
        "pausedDL" | "stoppedDL" => (ItemStatus::Paused, None, false),
        "queuedDL" | "checkingDL" | "allocating" | "metaDL" | "forcedMetaDL"
        | "checkingResumeData" => (ItemStatus::Queued, None, false),
        "pausedUP" | "stoppedUP" | "checkingUP" => (ItemStatus::Completed, None, false),
        "uploading" | "stalledUP" | "queuedUP" | "forcedUP" => (ItemStatus::Completed, None, true),
        // downloading, forcedDL, moving and states from newer versions.
        _ => (ItemStatus::Downloading, None, false),
    };
    let total = t
        .get("total_size")
        .or_else(|| t.get("size"))
        .and_then(Value::as_u64);
    let output_path = text(t.get("content_path")).or_else(|| {
        let save = text(t.get("save_path"))?;
        let name = text(t.get("name"))?;
        Some(format!("{}/{name}", save.trim_end_matches(['/', '\\'])))
    });
    Some(DownloadItem {
        id,
        title: text(t.get("name")).unwrap_or_default(),
        category: text(t.get("category")).unwrap_or_default(),
        status,
        total_bytes: total,
        remaining_bytes: t.get("amount_left").and_then(Value::as_u64),
        eta: t
            .get("eta")
            .and_then(Value::as_u64)
            .filter(|&e| e > 0 && e < ETA_UNKNOWN)
            .map(Duration::from_secs),
        rate: (status == ItemStatus::Downloading)
            .then(|| t.get("dlspeed").and_then(Value::as_u64))
            .flatten(),
        output_path,
        message,
        seeding,
        step: None,
        step_percent: None,
        finished_at: None,
        retryable: false,
    })
}

#[async_trait]
impl DownloadClient for Qbittorrent {
    fn kind(&self) -> ClientKind {
        ClientKind::Qbittorrent
    }

    async fn test(&self) -> Result<ClientStatus, Error> {
        let version = self.call(true, "app/version", &[], Body::None).await?;
        let version = version.trim().to_string();
        if version.is_empty() || version.starts_with('<') {
            return Err(Error::Answer("no version in the answer".into()));
        }
        let categories = self.ensure_category().await?;
        let preferences = self.get_json("app/preferences", &[]).await?;
        let default_dir = text(preferences.get("save_path"));
        let category_dir = categories
            .get(self.connection.category())
            .and_then(|c| text(c.get("savePath")));
        let output_dirs = match (category_dir, default_dir) {
            (Some(c), _) if c.starts_with('/') || c.as_bytes().get(1) == Some(&b':') => vec![c],
            (Some(c), Some(d)) => vec![format!("{}/{c}", d.trim_end_matches(['/', '\\']))],
            (None, Some(d)) => vec![d],
            (Some(c), None) => vec![c],
            (None, None) => vec![],
        };
        Ok(ClientStatus {
            version,
            output_dirs,
        })
    }

    async fn add(&self, grab: &Grab) -> Result<String, Error> {
        let category = self.connection.category().to_string();
        let (hash, body) = match &grab.source {
            GrabSource::Magnet(magnet) => (
                info_hash_of_magnet(magnet).or_else(|| grab.info_hash.clone()),
                Body::Multipart(
                    vec![
                        ("urls".into(), magnet.clone()),
                        ("category".into(), category),
                    ],
                    None,
                ),
            ),
            GrabSource::Url(url) => (
                grab.info_hash.clone(),
                Body::Multipart(
                    vec![("urls".into(), url.clone()), ("category".into(), category)],
                    None,
                ),
            ),
            GrabSource::File { file_name, bytes } => (
                info_hash_of_file(bytes).or_else(|| grab.info_hash.clone()),
                Body::Multipart(
                    vec![("category".into(), category)],
                    Some((file_name.clone(), bytes.clone())),
                ),
            ),
        };
        let Some(hash) = hash.map(|h| h.to_ascii_lowercase()) else {
            return Err(Error::Refused(
                "the torrent's info hash is unknown; fetch the .torrent file first".into(),
            ));
        };
        let answer = self.call(false, "torrents/add", &[], body).await?;
        match answer.trim() {
            "Fails." => Err(Error::Refused("qBittorrent did not add the torrent".into())),
            _ => Ok(hash),
        }
    }

    async fn items(&self) -> Result<Vec<DownloadItem>, Error> {
        let category = self.connection.category();
        let list = self
            .get_json("torrents/info", &[("category", category)])
            .await?;
        let list = list
            .as_array()
            .ok_or_else(|| Error::Answer("the torrent list is not a list".into()))?;
        Ok(list
            .iter()
            .filter_map(item)
            .filter(|i| i.category == category)
            .collect())
    }

    async fn remove(&self, id: &str, delete_data: bool) -> Result<(), Error> {
        self.call(
            false,
            "torrents/delete",
            &[],
            Body::Form(vec![
                ("hashes".into(), id.to_ascii_lowercase()),
                ("deleteFiles".into(), delete_data.to_string()),
            ]),
        )
        .await?;
        Ok(())
    }

    async fn pause(&self, id: &str) -> Result<(), Error> {
        self.switch(id, "torrents/stop", "torrents/pause").await
    }

    async fn resume(&self, id: &str) -> Result<(), Error> {
        self.switch(id, "torrents/start", "torrents/resume").await
    }
}
