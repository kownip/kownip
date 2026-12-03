//! Download ahead: fills the store's head and tail of one file before anyone
//! plays it, with a bounded number of articles in flight.
//!
//! The reads are strict ([`infinidysk_vfs::Vfs::open_meta_window`]): a
//! missing article fails the fill instead of becoming filler, so only real
//! bytes reach the store. The writes wait for queue space ([`Store::put`]) and
//! never change when the file was last played.

use std::collections::HashSet;
use std::io::SeekFrom;
use std::pin::Pin;
use std::sync::Arc;

use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

use super::store::CHUNK;
use super::{Store, Wanted};
use crate::download::Error;
use crate::storage::stream::Stream;

/// How a fill ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filled {
    /// Fast start is off.
    Off,
    /// The file is poisoned (a read zero-filled one of its articles).
    Poisoned,
    /// Every byte in scope was already stored.
    Full,
    /// The budget has no room: download ahead never pushes out entries.
    NoRoom,
    /// Read and queued this many bytes.
    Filled { bytes: u64 },
    /// Stopped by the cancel token.
    Cancelled,
    /// A fill of the same file is running on this engine.
    InProgress,
}

/// One fill at a time per engine, so download ahead never has more than
/// one fill's `connections` articles in flight, whatever lane started it.
/// A fill of a file that is already filling or waiting returns
/// [`Filled::InProgress`] at once.
#[derive(Default)]
pub struct Gate {
    turn: tokio::sync::Mutex<()>,
    /// Layout keys of the fills running or waiting for their turn.
    files: std::sync::Mutex<HashSet<String>>,
}

/// Takes `key` out of [`Gate::files`] when the fill ends.
struct Claim<'a> {
    gate: &'a Gate,
    key: String,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.gate.files.lock().expect("fill keys").remove(&self.key);
    }
}

impl Gate {
    /// [`fill`] in its turn. Waiting for the turn ends on `cancel`.
    pub async fn fill(
        &self,
        store: &Arc<Store>,
        vfs: &infinidysk_vfs::Vfs,
        blob: &str,
        connections: usize,
        cancel: &CancellationToken,
    ) -> Result<Filled, Error> {
        let key = crate::storage::stream::layout_key(blob);
        if !self.files.lock().expect("fill keys").insert(key.clone()) {
            return Ok(Filled::InProgress);
        }
        let _claim = Claim { gate: self, key };
        let _turn = tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(Filled::Cancelled),
            turn = self.turn.lock() => turn,
        };
        fill(store, vfs, blob, connections, cancel).await
    }
}

/// Reads the bytes in scope that `store` lacks of the file in `blob` (an
/// engine stream blob) through `vfs`, `connections` articles at a time, and
/// writes them to the store.
pub async fn fill(
    store: &Arc<Store>,
    vfs: &infinidysk_vfs::Vfs,
    blob: &str,
    connections: usize,
    cancel: &CancellationToken,
) -> Result<Filled, Error> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(blob)
        .map_err(err)?;
    let meta = infinidysk_core::blob::decode_meta(&raw).map_err(err)?;
    let key = crate::storage::stream::layout_key(blob);
    let size = meta.size();
    let ranges = match store.wanted(&key, size) {
        Wanted::Off => return Ok(Filled::Off),
        Wanted::Poisoned => return Ok(Filled::Poisoned),
        Wanted::Full => return Ok(Filled::Full),
        Wanted::NoRoom => return Ok(Filled::NoRoom),
        Wanted::Ranges(r) => r,
    };
    let mut bytes = 0;
    for (a, b) in ranges {
        let mut reader = vfs.open_meta_window(&meta, connections).map_err(err)?;
        Pin::new(&mut reader).set_end(b);
        reader.seek(SeekFrom::Start(a)).await.map_err(err)?;
        let mut at = a;
        while at < b {
            let len = (b - at).min(CHUNK as u64) as usize;
            let mut data = vec![0; len];
            tokio::select! {
                () = cancel.cancelled() => return Ok(Filled::Cancelled),
                read = reader.read_exact(&mut data) => { read.map_err(err)?; }
            }
            let (s, k) = (Arc::clone(store), key.clone());
            tokio::task::spawn_blocking(move || s.put(&k, size, at, &data))
                .await
                .map_err(err)?;
            at += len as u64;
            bytes += len as u64;
        }
    }
    Ok(Filled::Filled { bytes })
}

fn err(e: impl std::fmt::Display) -> Error {
    Error::Refused(format!("usenet fast start: {e}"))
}
