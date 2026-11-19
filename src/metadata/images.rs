//! Downloading candidate artwork into the data directory. Port of
//! `internal/catalog/metadata/images.go`.
//!
//! A plain GET, no resizing: the provider serves each size, and moss stores
//! the one it asked for.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::{Error, ImageRef, MovieInfo, Result, Service};
use crate::catalog::{self, Image};

/// The largest image moss will store.
pub const MAX_IMAGE_BYTES: usize = 20 << 20;

fn image_exts() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        HashMap::from([
            ("image/jpeg", ".jpg"),
            ("image/png", ".png"),
            ("image/webp", ".webp"),
        ])
    })
}

/// Resolves a stored relative path under the data directory, or `None` if it
/// would escape it.
pub(super) fn safe_rel(data_dir: &str, rel: &str) -> Option<std::path::PathBuf> {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.split('/').any(|part| part == ".." || part == ".")
    {
        return None;
    }
    Some(std::path::Path::new(data_dir).join(rel))
}

impl Service {
    /// Deletes image files whose rows are gone. A missing file is fine; a path
    /// outside the data directory is skipped.
    pub(super) fn remove_image_files(&self, paths: &[String]) {
        for rel in paths {
            let Some(path) = safe_rel(&self.data_dir, rel) else {
                tracing::warn!(path = rel, "metadata: image path escapes data directory");
                continue;
            };
            if let Err(e) = std::fs::remove_file(&path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(path = %path.display(), error = %e, "metadata: remove image");
                }
            }
        }
    }
}

/// Keeps host and path only; query strings often carry credentials.
pub(super) fn redact(raw: &str) -> String {
    match reqwest::Url::parse(raw) {
        Ok(url) => format!("{}{}", url.host_str().unwrap_or_default(), url.path()),
        Err(_) => "(invalid url)".to_string(),
    }
}

/// Pairs an image kind with the candidate refs to choose from.
pub(super) struct ImageKinds {
    pub kind: String,
    pub refs: Vec<ImageRef>,
}

impl Service {
    /// Downloads the best poster, backdrop and logo of a movie.
    pub(super) async fn refresh_images(
        &self,
        movie_id: &str,
        m: &MovieInfo,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        self.refresh_images_for(
            catalog::OWNER_MOVIE,
            movie_id,
            vec![
                ImageKinds {
                    kind: catalog::IMAGE_POSTER.to_string(),
                    refs: m.posters.clone(),
                },
                ImageKinds {
                    kind: catalog::IMAGE_BACKDROP.to_string(),
                    refs: m.backdrops.clone(),
                },
                ImageKinds {
                    kind: catalog::IMAGE_LOGO.to_string(),
                    refs: m.logos.clone(),
                },
            ],
            cancel,
        )
        .await
    }

    /// Downloads the first candidate of each kind for one owner. Failures are
    /// logged and leave the previous record in place; only store errors are
    /// returned.
    pub(super) async fn refresh_images_for(
        &self,
        owner_kind: &str,
        owner_id: &str,
        kinds: Vec<ImageKinds>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let existing = self
            .store
            .list_images(owner_kind, owner_id)
            .await
            .map_err(|e| Error::Catalog(e).context("metadata: list images"))?;
        for kind in kinds {
            let Some(source) = kind.refs.first().map(|r| r.url.clone()) else {
                continue;
            };
            let old = existing.iter().find(|image| image.kind == kind.kind);
            if let Some(old) = old {
                if old.source_url == source {
                    if let Some(path) = safe_rel(&self.data_dir, &old.file_path) {
                        if let Ok(meta) = tokio::fs::metadata(&path).await {
                            if meta.is_file() {
                                continue;
                            }
                        }
                    }
                }
            }
            let rel = match self.download(owner_id, &kind.kind, &source, cancel).await {
                Ok(rel) => rel,
                Err(e) => {
                    tracing::warn!(
                        owner_kind,
                        owner = owner_id,
                        kind = %kind.kind,
                        url = %redact(&source),
                        "image download failed: {e}"
                    );
                    continue;
                }
            };
            let image = Image {
                owner_kind: owner_kind.to_string(),
                owner_id: owner_id.to_string(),
                kind: kind.kind.clone(),
                file_path: rel.clone(),
                source_url: source.clone(),
                created_at: (self.now)(),
                ..Image::default()
            };
            self.store
                .replace_images(owner_kind, owner_id, &kind.kind, &[image])
                .await
                .map_err(|e| Error::Catalog(e).context("metadata: replace images"))?;
            // The extension may differ from the old file's; drop the orphan.
            if let Some(old) = old {
                if old.file_path != rel {
                    if let Some(path) = safe_rel(&self.data_dir, &old.file_path) {
                        let _ = tokio::fs::remove_file(path).await;
                    }
                }
            }
        }
        Ok(())
    }

    /// Fetches `src` into `<data_dir>/images/<owner_id>/<kind><ext>` atomically
    /// and returns the slash-separated path relative to the data directory.
    async fn download(
        &self,
        owner_id: &str,
        kind: &str,
        src: &str,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<String> {
        // Go builds the request with the task's context, so a cancelled
        // refresh sends nothing.
        if cancel.is_cancelled() {
            return Err(Error::Canceled);
        }
        let response = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Canceled),
            response = self.client.get(src).send() => response.map_err(|e| {
                // reqwest's error embeds the URL; keep only the cause's text.
                Error::Message(e.to_string())
            })?,
        };
        let status = response.status();
        if status != reqwest::StatusCode::OK {
            return Err(Error::message(format!("status {}", status.as_u16())));
        }
        let media_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        let Some(ext) = image_exts().get(media_type.as_str()) else {
            return Err(Error::message(format!(
                "unsupported content type {media_type:?}"
            )));
        };
        if response
            .content_length()
            .is_some_and(|length| length as usize > MAX_IMAGE_BYTES)
        {
            return Err(Error::message("image too large"));
        }

        let dir = std::path::Path::new(&self.data_dir)
            .join("images")
            .join(owner_id);
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| Error::Message(e.to_string()))?;
        let tmp = dir.join(format!("{kind}.{}.tmp", random_suffix()));
        let mut body = response;
        let mut written: usize = 0;
        let mut file = tokio::fs::File::create(&tmp)
            .await
            .map_err(|e| Error::Message(e.to_string()))?;
        let result: Result<()> = async {
            while let Some(chunk) = body
                .chunk()
                .await
                .map_err(|e| Error::Message(e.to_string()))?
            {
                written += chunk.len();
                if written > MAX_IMAGE_BYTES {
                    return Err(Error::message("image too large"));
                }
                tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
                    .await
                    .map_err(|e| Error::Message(e.to_string()))?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        tokio::io::AsyncWriteExt::flush(&mut file)
            .await
            .map_err(|e| Error::Message(e.to_string()))?;
        drop(file);

        if cancel.is_cancelled() {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(Error::Canceled);
        }
        let final_path = dir.join(format!("{kind}{ext}"));
        if let Err(e) = set_mode_644(&tmp).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(Error::Message(e));
        }
        if let Err(e) = tokio::fs::rename(&tmp, &final_path).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(Error::Message(e.to_string()));
        }
        Ok(format!("images/{owner_id}/{kind}{ext}"))
    }
}

fn random_suffix() -> String {
    let mut bytes = [0u8; 8];
    let _ = getrandom::getrandom(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(unix)]
async fn set_mode_644(path: &std::path::Path) -> std::result::Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(unix))]
async fn set_mode_644(_path: &std::path::Path) -> std::result::Result<(), String> {
    Ok(())
}
