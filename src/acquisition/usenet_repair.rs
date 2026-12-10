//! PAR2 repair of on-demand Usenet files.
//!
//! When a health check finds a file's articles gone twice and the release
//! kept PAR2 volumes, the check hands the file here instead of acting
//! (`usenet_health`). One repair runs at a time, in the background:
//! 1. map the PAR2 set's files to the posted files (by name, then size, then
//!    the MD5 of the first 16 KiB) and STAT their articles;
//! 2. read the index and as many recovery volumes as the missing slices
//!    need, in memory (at most [`PAR2_BYTES`]);
//! 3. stream every other needed article once through InfiniDysk's RS
//!    decoder (`infinidysk_par2::Repair`), never keeping the release;
//! 4. cut the rebuilt slices into the missing articles and write each as a
//!    patch under `<data dir>/usenet/patches/<job>/`, listed in
//!    `patches.json` there. The engine's clients serve them in place of
//!    the provider's (`engine_usenet::Patch`).
//!
//! Requests go through the engine's shared client, at most
//! [`MAX_IN_FLIGHT`] at once, and wait while a Usenet stream or download is
//! open. Shutdown cancels a repair; the file is due again at the next start
//! and the repair starts over (it keeps no partial state).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::StreamExt as _;
use infinidysk_core::FileMeta;
use infinidysk_nntp::{Body, Client, Workload};
use infinidysk_par2::{Id, Rank, Reader, Repair};
use tokio_util::sync::CancellationToken;

use super::usenet_health::{error_text, segment_ids};
use crate::download::engine_usenet::{self, Par2Volume, Patch, UsenetEngine, UsenetRelease};
use crate::platform::background::Background;
use crate::platform::db::{self, Db};
use crate::timestamp::Timestamp;

/// Article requests in flight for one repair.
pub const MAX_IN_FLIGHT: usize = 10;
/// PAR2 volume bytes a repair may hold in memory.
pub const PAR2_BYTES: usize = 256 << 20;
/// The RS decoder's workspace limit.
pub const WORKSPACE_BYTES: usize = 512 << 20;
/// How often a paused repair looks again.
const PAUSE: Duration = Duration::from_millis(200);
/// Passes that found more articles gone and started over.
const MAX_RESTARTS: usize = 3;

/// How a repair ended.
#[derive(Debug)]
pub enum Outcome {
    /// The rebuilt articles, written and served. Empty when nothing was
    /// missing any more.
    Repaired(Vec<Patch>),
    /// The PAR2 set cannot rebuild the file; why.
    Unrepairable(String),
    /// The provider failed; try again later. Why.
    Retry(String),
    /// Shutdown.
    Cancelled,
}

/// Why one request did not answer.
enum Stop {
    /// 430, or a damaged body.
    Gone,
    /// Any other provider error.
    Retry(&'static str),
    Cancelled,
}

/// Why a repair stopped early.
enum Fail {
    Unrepairable(String),
    Retry(String),
    Cancelled,
    /// More articles turned out gone: (source, article).
    Restart(BTreeSet<(usize, usize)>),
}

impl From<Stop> for Fail {
    fn from(s: Stop) -> Fail {
        match s {
            Stop::Gone => Fail::Unrepairable("a PAR2 article is gone".into()),
            Stop::Retry(why) => Fail::Retry(why.into()),
            Stop::Cancelled => Fail::Cancelled,
        }
    }
}

fn par2(e: infinidysk_par2::Error) -> Fail {
    match e {
        infinidysk_par2::Error::Cancelled => Fail::Cancelled,
        e => Fail::Unrepairable(format!("PAR2: {e}")),
    }
}

fn unrepairable(why: &str) -> Fail {
    Fail::Unrepairable(why.to_string())
}

/// Where a repair reads: the engine's shared client, and the engines whose
/// streams and downloads it gives way to.
struct Link<'a> {
    client: &'a Client,
    gives_way_to: &'a [Arc<UsenetEngine>],
}

/// Waits while a stream or download of `link`'s engines is open.
async fn gate(link: &Link<'_>, cancel: &CancellationToken) -> Result<(), Stop> {
    loop {
        if cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        if !engine_usenet::busy(link.gives_way_to) {
            return Ok(());
        }
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = tokio::time::sleep(PAUSE) => {}
        }
    }
}

fn stop(e: &infinidysk_nntp::Error) -> Stop {
    use infinidysk_nntp::Error as E;
    match e {
        E::NotFound | E::Yenc(_) | E::CrcMismatch { .. } | E::TooLarge => Stop::Gone,
        e => Stop::Retry(error_text(e)),
    }
}

async fn body(link: &Link<'_>, id: &str, cancel: &CancellationToken) -> Result<Body, Stop> {
    gate(link, cancel).await?;
    tokio::select! {
        r = link.client.body_with(id, Workload::Health, None, None, None) => r.map_err(|e| stop(&e)),
        _ = cancel.cancelled() => Err(Stop::Cancelled),
    }
}

async fn stat(link: &Link<'_>, id: &str, cancel: &CancellationToken) -> Result<(), Stop> {
    gate(link, cancel).await?;
    tokio::select! {
        r = link.client.stat(id, Workload::Health, None) => r.map_err(|e| stop(&e)),
        _ = cancel.cancelled() => Err(Stop::Cancelled),
    }
}

/// One posted data file.
struct Posted {
    name: String,
    ids: Vec<String>,
}

/// What the first articles of a posted file tell.
#[derive(Default, Clone)]
struct Head {
    file_size: Option<u64>,
    /// The decoded size of every article but the last.
    part: Option<u64>,
    hash_16k: Option<Id>,
}

/// A PAR2 source mapped to a posted file.
struct Source {
    posted: usize,
    length: u64,
    /// Global slice indices.
    first: usize,
    /// Decoded article sizes.
    lengths: Vec<u64>,
}

impl Source {
    fn offset(&self, k: usize) -> u64 {
        self.lengths[..k].iter().sum()
    }
}

/// Repairs the file with layout `meta` (named `name`) of job `job` from
/// `release`'s PAR2 set, and writes the patches. It reads through `client`
/// and pauses while a stream or download of `gives_way_to` is open.
pub async fn repair(
    client: &Client,
    gives_way_to: &[Arc<UsenetEngine>],
    release: &UsenetRelease,
    meta: &FileMeta,
    name: &str,
    job: &str,
    cancel: &CancellationToken,
) -> Outcome {
    let link = Link {
        client,
        gives_way_to,
    };
    let rebuilt = match run(&link, release, meta, name, cancel).await {
        Ok(r) => r,
        Err(Fail::Unrepairable(why)) => return Outcome::Unrepairable(why),
        Err(Fail::Retry(why)) => return Outcome::Retry(why),
        Err(Fail::Cancelled) => return Outcome::Cancelled,
        Err(Fail::Restart(_)) => {
            return Outcome::Unrepairable("articles kept going missing during the repair".into())
        }
    };
    if rebuilt.is_empty() {
        return Outcome::Repaired(Vec::new());
    }
    match write_patches(job, rebuilt).await {
        Ok(patches) => Outcome::Repaired(patches),
        Err(why) => Outcome::Retry(why),
    }
}

/// A rebuilt article: its id, offset, posted file size and bytes.
type Rebuilt = (String, u64, u64, Vec<u8>);

async fn run(
    link: &Link<'_>,
    release: &UsenetRelease,
    meta: &FileMeta,
    name: &str,
    cancel: &CancellationToken,
) -> Result<Vec<Rebuilt>, Fail> {
    let posted = posted_files(release, meta, name)?;
    let wanted: HashSet<String> = segment_ids(meta).into_iter().collect();
    let affected: HashSet<usize> = posted
        .iter()
        .enumerate()
        .filter(|(_, p)| p.ids.iter().any(|id| wanted.contains(id)))
        .map(|(i, _)| i)
        .collect();
    if affected.is_empty() {
        return Err(unrepairable("the file is not among the release's files"));
    }
    if release.par2.is_empty() {
        return Err(unrepairable("the release has no PAR2 volumes"));
    }
    let heads = heads(link, &posted, cancel).await?;
    let mut covered = false;
    let mut out = Vec::new();
    for group in groups(&release.par2) {
        let mut reader = Reader::default();
        let mut pushed = HashSet::new();
        // The metadata: the smallest volume that has it.
        for &v in &group {
            read_volume(link, &release.par2[v], &mut reader, cancel).await?;
            pushed.insert(v);
            if !reader.sets().is_empty() {
                break;
            }
        }
        let mut plans = Vec::new();
        for set in reader.sets() {
            let Ok(rs) = reader.repair_set(set) else {
                continue;
            };
            let map = map_sources(&rs, &posted, &heads);
            if !map.iter().flatten().any(|p| affected.contains(p)) {
                continue;
            }
            let Some(map) = map.into_iter().collect::<Option<Vec<usize>>>() else {
                return Err(unrepairable("a file of the PAR2 set is not in the release"));
            };
            plans.push((set, map));
        }
        for (set, map) in plans {
            covered = true;
            let mut known = BTreeSet::new();
            let mut restarts = 0;
            loop {
                let fixed = fix_set(
                    link,
                    &release.par2,
                    &group,
                    &mut reader,
                    &mut pushed,
                    set,
                    &map,
                    &posted,
                    &heads,
                    &known,
                    cancel,
                )
                .await;
                match fixed {
                    Ok(r) => {
                        out.extend(r);
                        break;
                    }
                    Err(Fail::Restart(more)) if restarts < MAX_RESTARTS => {
                        restarts += 1;
                        known.extend(more);
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    }
    if !covered {
        return Err(unrepairable("no PAR2 set covers the file"));
    }
    Ok(out)
}

/// The release's data files; a release kept before them falls back to the
/// file itself (a plain post).
fn posted_files(release: &UsenetRelease, meta: &FileMeta, name: &str) -> Result<Vec<Posted>, Fail> {
    if !release.files.is_empty() {
        return Ok(release
            .files
            .iter()
            .map(|f| Posted {
                name: f.name.clone(),
                ids: f.segments.iter().map(|s| s.id.clone()).collect(),
            })
            .collect());
    }
    match meta {
        FileMeta::Nzb(f) => Ok(vec![Posted {
            name: name.to_string(),
            ids: f.segments.items.iter().map(|s| s.id.clone()).collect(),
        }]),
        FileMeta::Multipart(_) => Err(unrepairable("the release's data files are not known")),
    }
}

/// The first articles of every posted file: the size, the article size and
/// the MD5 of the first 16 KiB. A file whose first article is gone is read
/// from its second (its offset is the article size).
async fn heads(
    link: &Link<'_>,
    posted: &[Posted],
    cancel: &CancellationToken,
) -> Result<Vec<Head>, Fail> {
    let results: Vec<Result<Head, Stop>> = futures_util::stream::iter(0..posted.len())
        .map(|i| async move {
            let p = &posted[i];
            let Some(first) = p.ids.first() else {
                return Ok(Head::default());
            };
            match body(link, first, cancel).await {
                Ok(b) => Ok(Head {
                    file_size: Some(b.file_size),
                    part: Some(b.data.len() as u64),
                    hash_16k: (b.data.len() >= 16 << 10 || b.data.len() as u64 == b.file_size)
                        .then(|| infinidysk_par2::hash_16k(&b.data)),
                }),
                Err(Stop::Gone) => match p.ids.get(1) {
                    Some(second) => match body(link, second, cancel).await {
                        Ok(b) => Ok(Head {
                            file_size: Some(b.file_size),
                            part: Some(b.offset),
                            hash_16k: None,
                        }),
                        Err(Stop::Gone) => Ok(Head::default()),
                        Err(e) => Err(e),
                    },
                    None => Ok(Head::default()),
                },
                Err(e) => Err(e),
            }
        })
        .buffered(MAX_IN_FLIGHT)
        .collect()
        .await;
    results.into_iter().map(|r| r.map_err(Fail::from)).collect()
}

/// The PAR2 volumes by set name (`x.par2`, `x.vol00+01.par2`), each
/// smallest first.
fn groups(volumes: &[Par2Volume]) -> Vec<Vec<usize>> {
    let mut by: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, v) in volumes.iter().enumerate() {
        let base = base_name(&v.name);
        match by.iter_mut().find(|(b, _)| *b == base) {
            Some((_, list)) => list.push(i),
            None => by.push((base, vec![i])),
        }
    }
    by.into_iter()
        .map(|(_, mut list)| {
            list.sort_by_key(|&i| (volumes[i].size.unwrap_or(u64::MAX), i));
            list
        })
        .collect()
}

/// `x` of `x.par2` and `x.vol03+04.par2`.
fn base_name(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".par2").unwrap_or(&lower);
    match stem.rfind(".vol") {
        Some(i) if blocks_of(&stem[i + 4..]).is_some() => stem[..i].to_string(),
        _ => stem.to_string(),
    }
}

/// The block count of `03+04` (4).
fn blocks_of(tail: &str) -> Option<u64> {
    let (first, count) = tail.split_once(['+', '-'])?;
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    count.parse().ok()
}

/// The recovery blocks the names of `group` promise; `None` when no name
/// tells.
fn named_blocks(volumes: &[Par2Volume], group: &[usize]) -> Option<u64> {
    let counts: Vec<u64> = group
        .iter()
        .filter_map(|&i| {
            let lower = volumes[i].name.to_ascii_lowercase();
            let stem = lower.strip_suffix(".par2")?;
            let at = stem.rfind(".vol")?;
            blocks_of(&stem[at + 4..])
        })
        .collect();
    (!counts.is_empty()).then(|| counts.iter().sum())
}

/// Reads a whole PAR2 volume into `reader`, in order. A gone article is
/// a gap (the packet it was in is lost).
async fn read_volume(
    link: &Link<'_>,
    volume: &Par2Volume,
    reader: &mut Reader,
    cancel: &CancellationToken,
) -> Result<(), Fail> {
    let ids: Vec<String> = volume.segments.iter().map(|s| s.id.clone()).collect();
    let mut bodies = futures_util::stream::iter(ids)
        .map(|id| async move { body(link, &id, cancel).await })
        .buffered(MAX_IN_FLIGHT);
    while let Some(r) = bodies.next().await {
        match r {
            Ok(b) => {
                if !reader.push_bounded(&b.data, PAR2_BYTES) {
                    return Err(unrepairable("the PAR2 volumes do not fit in memory"));
                }
            }
            Err(Stop::Gone) => reader.end_volume(),
            Err(e) => return Err(e.into()),
        }
    }
    reader.end_volume();
    Ok(())
}

/// The posted file of each PAR2 source: by name, then by size, then by the
/// MD5 of the first 16 KiB. `None` where nothing matches.
fn map_sources(
    rs: &infinidysk_par2::RepairSet<'_>,
    posted: &[Posted],
    heads: &[Head],
) -> Vec<Option<usize>> {
    let sources = rs.sources();
    let mut map: Vec<Option<usize>> = vec![None; sources.len()];
    let mut used = HashSet::new();
    for (i, s) in sources.iter().enumerate() {
        if let Some(p) = posted
            .iter()
            .enumerate()
            .position(|(j, p)| p.name == s.file.name && !used.contains(&j))
        {
            used.insert(p);
            map[i] = Some(p);
        }
    }
    for (i, s) in sources.iter().enumerate() {
        if map[i].is_some() {
            continue;
        }
        let by_size: Vec<usize> = (0..posted.len())
            .filter(|j| !used.contains(j) && heads[*j].file_size == Some(s.file.length))
            .collect();
        let pick = match by_size.as_slice() {
            [one] => Some(*one),
            _ => by_size
                .iter()
                .copied()
                .find(|j| heads[*j].hash_16k == Some(s.file.hash_16k)),
        };
        if let Some(p) = pick {
            used.insert(p);
            map[i] = Some(p);
        }
    }
    map
}

/// The decoded article sizes of a posted file of `length` bytes in `n`
/// articles: all `part` but the last.
fn layout(head: &Head, length: u64, n: usize) -> Option<Vec<u64>> {
    if n == 0 || head.file_size.is_some_and(|s| s != length) {
        return None;
    }
    if n == 1 {
        return Some(vec![length]);
    }
    let part = head.part.filter(|&p| p > 0)?;
    if length.div_ceil(part) != n as u64 {
        return None;
    }
    let mut lengths = vec![part; n - 1];
    lengths.push(length - part * (n as u64 - 1));
    Some(lengths)
}

/// The local slices bytes `start..end` of a source touch.
fn slices_of(start: u64, end: u64, size: u64) -> std::ops::RangeInclusive<usize> {
    (start / size) as usize..=((end - 1) / size) as usize
}

/// Repairs one PAR2 set: finds the missing articles, reads enough
/// recovery blocks, streams the rest through the decoder and returns the
/// rebuilt articles. `known` are articles found gone by an earlier pass.
#[allow(clippy::too_many_arguments)]
async fn fix_set(
    link: &Link<'_>,
    volumes: &[Par2Volume],
    group: &[usize],
    reader: &mut Reader,
    pushed: &mut HashSet<usize>,
    set: Id,
    map: &[usize],
    posted: &[Posted],
    heads: &[Head],
    known: &BTreeSet<(usize, usize)>,
    cancel: &CancellationToken,
) -> Result<Vec<Rebuilt>, Fail> {
    let (size, sources) = {
        let rs = reader.repair_set(set).map_err(par2)?;
        let mut sources = Vec::new();
        for (s, &p) in rs.sources().iter().zip(map) {
            let lengths =
                layout(&heads[p], s.file.length, posted[p].ids.len()).ok_or_else(|| {
                    unrepairable("the articles of a protected file are not evenly sized")
                })?;
            sources.push(Source {
                posted: p,
                length: s.file.length,
                first: s.slices.start,
                lengths,
            });
        }
        (rs.slice_size() as u64, sources)
    };

    // The missing articles, and the slices they touch.
    let mut missing: BTreeSet<(usize, usize)> = known.clone();
    let checks: Vec<(usize, usize)> = sources
        .iter()
        .enumerate()
        .flat_map(|(si, s)| (0..s.lengths.len()).map(move |k| (si, k)))
        .collect();
    let sources_ref = &sources;
    let mut stats = futures_util::stream::iter(checks)
        .map(|(si, k)| async move {
            let id = &posted[sources_ref[si].posted].ids[k];
            (si, k, stat(link, id, cancel).await)
        })
        .buffer_unordered(MAX_IN_FLIGHT);
    while let Some((si, k, r)) = stats.next().await {
        match r {
            Ok(()) => {}
            Err(Stop::Gone) => {
                missing.insert((si, k));
            }
            Err(e) => return Err(e.into()),
        }
    }
    drop(stats);
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    let mut lost: BTreeSet<usize> = BTreeSet::new();
    for &(si, k) in &missing {
        let s = &sources[si];
        let start = s.offset(k);
        for local in slices_of(start, start + s.lengths[k], size) {
            lost.insert(s.first + local);
        }
    }
    let lost: Vec<usize> = lost.into_iter().collect();
    if let Some(blocks) = named_blocks(volumes, group) {
        if blocks < lost.len() as u64 {
            return Err(Fail::Unrepairable(format!(
                "{blocks} recovery blocks for {} missing slices",
                lost.len()
            )));
        }
    }

    // Recovery volumes, smallest first, until the blocks can rebuild every
    // missing slice.
    let mut rank = Rank::new(&lost).map_err(par2)?;
    let mut from = reader
        .recovery_rank(set, size as usize, 0, &mut rank)
        .map_err(par2)?;
    for &v in group {
        if rank.full() {
            break;
        }
        if !pushed.insert(v) {
            continue;
        }
        read_volume(link, &volumes[v], reader, cancel).await?;
        from = reader
            .recovery_rank(set, size as usize, from, &mut rank)
            .map_err(par2)?;
    }
    if !rank.full() {
        return Err(Fail::Unrepairable(format!(
            "not enough recovery blocks for {} missing slices",
            lost.len()
        )));
    }

    let rs = reader.repair_set(set).map_err(par2)?;
    let inputs = rs
        .inputs()
        .ok_or_else(|| unrepairable("the PAR2 set lacks slice checksums"))?;
    let cancelled = || cancel.is_cancelled();
    let mut decoder = Repair::new(
        size as usize,
        inputs,
        &lost,
        rs.recovery(),
        WORKSPACE_BYTES,
        cancelled,
    )
    .map_err(par2)?;
    let lost_set: HashSet<usize> = lost.iter().copied().collect();

    // One pass over the articles that hold a present slice.
    let mut more = BTreeSet::new();
    for (si, s) in sources.iter().enumerate() {
        let wanted: Vec<usize> = (0..s.lengths.len())
            .filter(|&k| {
                let start = s.offset(k);
                slices_of(start, start + s.lengths[k], size)
                    .any(|l| !lost_set.contains(&(s.first + l)))
            })
            .collect();
        let mut slice = SliceBuf::default();
        let mut bodies = futures_util::stream::iter(wanted)
            .map(|k| async move { (k, body(link, &posted[s.posted].ids[k], cancel).await) })
            .buffered(MAX_IN_FLIGHT);
        while let Some((k, r)) = bodies.next().await {
            let b = match r {
                Ok(b) => b,
                Err(Stop::Gone) => {
                    more.insert((si, k));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let start = s.offset(k);
            if b.offset != start || b.data.len() as u64 != s.lengths[k] || b.file_size != s.length {
                return Err(unrepairable(
                    "the articles of a protected file are not evenly sized",
                ));
            }
            let bad = slice.push(s, size, &lost_set, start, &b.data, &mut decoder, cancel)?;
            for local in bad {
                // A present slice that fails its checksum: its articles are bad.
                let (lo, hi) = (
                    local as u64 * size,
                    ((local as u64 + 1) * size).min(s.length),
                );
                let mut at = 0;
                for (k, len) in s.lengths.iter().enumerate() {
                    if at < hi && at + len > lo {
                        more.insert((si, k));
                    }
                    at += len;
                }
            }
        }
    }
    if !more.is_empty() {
        return Err(Fail::Restart(more));
    }
    let recovered = decoder.finish(cancelled).map_err(par2)?;
    let by_index: HashMap<usize, &[u8]> = recovered
        .iter()
        .map(|r| (r.index, r.data.as_slice()))
        .collect();

    let mut out = Vec::new();
    for &(si, k) in &missing {
        let s = &sources[si];
        let start = s.offset(k);
        let end = start + s.lengths[k];
        let mut data = Vec::with_capacity(s.lengths[k] as usize);
        for local in slices_of(start, end, size) {
            let piece = by_index
                .get(&(s.first + local))
                .ok_or_else(|| unrepairable("a rebuilt slice is missing"))?;
            let at = local as u64 * size;
            let lo = start.max(at) - at;
            let hi = end.min(at + piece.len() as u64) - at;
            data.extend_from_slice(&piece[lo as usize..hi as usize]);
        }
        if data.len() as u64 != s.lengths[k] {
            return Err(unrepairable("a rebuilt article has the wrong size"));
        }
        out.push((posted[s.posted].ids[k].clone(), start, s.length, data));
    }
    Ok(out)
}

/// Collects the bytes of one present slice as articles arrive in order.
#[derive(Default)]
struct SliceBuf {
    /// The local slice `buf` holds, from its start.
    at: Option<usize>,
    buf: Vec<u8>,
}

impl SliceBuf {
    /// Adds an article's bytes at `start`; feeds each completed present
    /// slice to the decoder. Returns the local slices that failed their
    /// checksum.
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        s: &Source,
        size: u64,
        lost: &HashSet<usize>,
        start: u64,
        mut data: &[u8],
        decoder: &mut Repair<'_>,
        cancel: &CancellationToken,
    ) -> Result<Vec<usize>, Fail> {
        let mut bad = Vec::new();
        let mut off = start;
        while !data.is_empty() {
            let local = (off / size) as usize;
            let slice_start = local as u64 * size;
            let slice_end = (slice_start + size).min(s.length);
            let take = ((slice_end - off) as usize).min(data.len());
            if !lost.contains(&(s.first + local)) {
                if off == slice_start {
                    self.at = Some(local);
                    self.buf.clear();
                }
                if self.at == Some(local) && slice_start + self.buf.len() as u64 == off {
                    self.buf.extend_from_slice(&data[..take]);
                    if off + take as u64 == slice_end {
                        match decoder.feed(s.first + local, &self.buf, || cancel.is_cancelled()) {
                            Ok(()) => {}
                            Err(infinidysk_par2::Error::Slice { .. }) => bad.push(local),
                            Err(e) => return Err(par2(e)),
                        }
                        self.at = None;
                        self.buf.clear();
                    }
                } else {
                    self.at = None;
                }
            }
            off += take as u64;
            data = &data[take..];
        }
        Ok(bad)
    }
}

/// Writes rebuilt articles as patch files of `job`, adds them to the job's
/// patch list, and serves them.
async fn write_patches(job: &str, rebuilt: Vec<Rebuilt>) -> Result<Vec<Patch>, String> {
    use sha1::Digest as _;
    let root = engine_usenet::patches_dir()
        .ok_or_else(|| "the Usenet engine is not configured".to_string())?;
    let folder = engine_usenet::safe(job);
    let dir = root.join(&folder);
    let io = |_: std::io::Error| "cannot write the repaired articles".to_string();
    tokio::fs::create_dir_all(&dir).await.map_err(io)?;
    let mut patches = Vec::with_capacity(rebuilt.len());
    for (id, offset, file_size, data) in rebuilt {
        let hash = sha1::Sha1::digest(id.as_bytes());
        let name: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        let path = format!("{folder}/{name}.bin");
        tokio::fs::write(root.join(&path), &data)
            .await
            .map_err(io)?;
        patches.push(Patch {
            message_id: id,
            path,
            offset,
            length: data.len() as u64,
            file_size,
        });
    }
    let list_path = dir.join(engine_usenet::PATCH_LIST);
    let mut list: Vec<Patch> = match tokio::fs::read(&list_path).await {
        Ok(raw) => serde_json::from_slice(&raw).unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    list.retain(|p| !patches.iter().any(|n| n.message_id == p.message_id));
    list.extend(patches.iter().cloned());
    let tmp = dir.join(format!("{}.tmp", engine_usenet::PATCH_LIST));
    tokio::fs::write(&tmp, serde_json::to_vec(&list).expect("patches are JSON"))
        .await
        .map_err(io)?;
    tokio::fs::rename(&tmp, &list_path).await.map_err(io)?;
    engine_usenet::add_patches(job, patches.clone());
    Ok(patches)
}

/// Records `patches` of `job` (`usenet_patches`).
pub async fn save_patches(db: &Db, job: &str, patches: &[Patch]) -> Result<(), db::Error> {
    let now = Timestamp::now().0;
    for p in patches {
        db.query(
            "INSERT INTO usenet_patches (job_id, message_id, path, byte_offset, length, \
             file_size, created_at) VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (job_id, message_id) DO UPDATE SET path = excluded.path, \
             byte_offset = excluded.byte_offset, length = excluded.length, \
             file_size = excluded.file_size, created_at = excluded.created_at",
        )
        .bind(job)
        .bind(p.message_id.as_str())
        .bind(p.path.as_str())
        .bind(p.offset as i64)
        .bind(p.length as i64)
        .bind(p.file_size as i64)
        .bind(now)
        .execute(db)
        .await?;
    }
    Ok(())
}

/// Deletes the patches of jobs no live file uses any more (no
/// `usenet_health` row): rows, files and the served copies. Returns how
/// many jobs it cleared.
pub async fn drop_orphans(db: &Db) -> Result<usize, db::Error> {
    let rows = db
        .query(
            "SELECT DISTINCT job_id FROM usenet_patches WHERE job_id NOT IN \
             (SELECT job_id FROM usenet_health WHERE job_id IS NOT NULL)",
        )
        .fetch_all(db)
        .await?;
    let mut n = 0;
    for row in rows {
        let job: String = row.get("job_id")?;
        db.query("DELETE FROM usenet_patches WHERE job_id = ?")
            .bind(job.as_str())
            .execute(db)
            .await?;
        engine_usenet::forget_patches(&job);
        if let Some(root) = engine_usenet::patches_dir() {
            let dir = root.join(engine_usenet::safe(&job));
            if let Err(e) = tokio::fs::remove_dir_all(&dir).await {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(job = %job, "usenet repair: cannot delete the patches");
                }
            }
        }
        n += 1;
    }
    Ok(n)
}

// ---- one repair at a time ----

/// The repair queue of one health service: repairs run one at a time, on its
/// background work, and stop when that work is cancelled.
pub struct Repairs {
    run: tokio::sync::Mutex<()>,
    pending: Mutex<HashSet<String>>,
    released: tokio::sync::Notify,
    background: Background,
}

impl Repairs {
    /// An empty queue whose repairs run on `background`.
    pub fn new(background: Background) -> Repairs {
        Repairs {
            run: tokio::sync::Mutex::new(()),
            pending: Mutex::new(HashSet::new()),
            released: tokio::sync::Notify::new(),
            background,
        }
    }

    fn pending_set(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a repair of `file` is queued or running.
    pub fn pending(&self, file: &str) -> bool {
        self.pending_set().contains(file)
    }

    /// Queues `job` for `file` unless one is queued or running. Returns
    /// whether it queued.
    pub fn spawn<F>(
        self: &Arc<Self>,
        file: &str,
        job: impl FnOnce(CancellationToken) -> F + Send + 'static,
    ) -> bool
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        if !self.pending_set().insert(file.to_string()) {
            return false;
        }
        let file = file.to_string();
        let repairs = Arc::clone(self);
        let cancel = self.background.token();
        self.background.spawn("usenet.repair", async move {
            {
                let _one = repairs.run.lock().await;
                job(cancel).await;
            }
            repairs.pending_set().remove(&file);
            repairs.released.notify_waiters();
        });
        true
    }

    /// Waits until no repair of `file` is queued or running (tests).
    #[cfg(test)]
    pub(crate) async fn wait(&self, file: &str) {
        loop {
            let released = self.released.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            if !self.pending(file) {
                return;
            }
            released.await;
        }
    }
}

#[cfg(test)]
#[path = "usenet_repair_tests.rs"]
mod tests;
