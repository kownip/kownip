// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/queue/src/import.rs at ec0ec457. See LICENSES/infinidysk-MIT.txt.
//! Archive header scanning (RAR4, RAR5, 7z), split-part assembly, and nested
//! archive expansion onto [`Source::Member`] and [`Source::Plain`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::io::{self, SeekFrom};
use std::ops::Range;
use std::pin::Pin;
use std::sync::Arc;

use futures_util::stream::{self, StreamExt as _};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};

use super::keys::Keys;
use super::names::{self, Kind};
use super::{signature, Cause, PlanError, Progress, Source, Step, CONCURRENCY};
use crate::archive::crypt::{Crypt, Encryption, Kdf, BLOCK};
use crate::archive::{detect, rar, sevenzip, Format, Member, MemberReader, Part};
use crate::layout::Layout;
use crate::nntp::{self, Client};
use crate::reader::{Budget, Cache, ReaderOpts, SegmentReader};

pub(crate) const NESTED_DEPTH: usize = 3;

/// What reading the archives of one plan needs.
#[derive(Clone, Copy)]
pub(crate) struct Probe<'a> {
    pub client: &'a Arc<Client>,
    pub cache: &'a Arc<Cache>,
    pub budget: &'a Budget,
    pub keys: &'a Keys,
    pub blocklist: &'a [String],
    pub progress: &'a Progress,
}

/// One posted or nested file viewed as byte parts over `layout_volumes`.
#[derive(Clone)]
pub(crate) struct Volume {
    pub name: String,
    pub layout_volumes: Vec<Arc<Layout>>,
    pub parts: Vec<Part>,
    pub len: u64,
}

impl Volume {
    pub fn from_layout(name: String, layout: Arc<Layout>) -> Self {
        let len = layout.len();
        let parts = if len == 0 {
            Vec::new()
        } else {
            vec![Part {
                volume: 0,
                data: 0..len,
            }]
        };
        Self {
            name,
            layout_volumes: vec![layout],
            parts,
            len,
        }
    }

    pub fn from_source(name: String, source: &Source) -> Option<Self> {
        match source {
            Source::Plain { layout } => Some(Self::from_layout(name, Arc::clone(layout))),
            Source::Member { volumes, member } => {
                // An archive inside an encrypted one cannot be read in place: its parts
                // would be spans of a cipher chain.
                if member.crypt.is_some() {
                    return None;
                }
                Some(Self {
                    name,
                    layout_volumes: volumes.clone(),
                    parts: member.parts.clone(),
                    len: member.len(),
                })
            }
        }
    }

    /// Maps `range` (in this volume's coordinates) onto `(Arc<Layout>, Part)` slices.
    pub fn slice(&self, range: Range<u64>) -> Result<Vec<(Arc<Layout>, Part)>, PlanError> {
        if range.end > self.len {
            return Err(PlanError::refused_in(
                &self.name,
                "archive headers point past the end of the volume",
            ));
        }
        if range.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut at = 0u64;
        for part in &self.parts {
            let part_len = part.data.end - part.data.start;
            let end = at + part_len;
            let lo = range.start.max(at);
            let hi = range.end.min(end);
            if lo < hi {
                let local_start = part.data.start + (lo - at);
                let local_end = part.data.start + (hi - at);
                out.push((
                    Arc::clone(&self.layout_volumes[part.volume]),
                    Part {
                        volume: part.volume,
                        data: local_start..local_end,
                    },
                ));
            }
            at = end;
            if at >= range.end {
                break;
            }
        }
        Ok(out)
    }

    fn is_whole_single_layout(&self) -> Option<Arc<Layout>> {
        if self.layout_volumes.len() == 1
            && self.parts.len() == 1
            && self.parts[0].volume == 0
            && self.parts[0].data == (0..self.len)
        {
            Some(Arc::clone(&self.layout_volumes[0]))
        } else {
            None
        }
    }
}

pub(crate) struct PlannedEntry {
    pub path: Vec<String>,
    pub source: Source,
}

pub(crate) enum ProbeReader {
    Segment(Box<SegmentReader>),
    Member(MemberReader),
}

impl ProbeReader {
    pub fn open_volume(
        vol: &Volume,
        client: &Arc<Client>,
        cache: &Arc<Cache>,
        budget: &Budget,
    ) -> Result<Self, PlanError> {
        if let Some(layout) = vol.is_whole_single_layout() {
            let reader = SegmentReader::new(
                Arc::clone(client),
                layout,
                ReaderOpts::probe(),
                budget.clone(),
            )
            .with_cache(Arc::clone(cache));
            return Ok(Self::Segment(Box::new(reader)));
        }
        let member = Member {
            parts: vol.parts.clone(),
            crypt: None,
        };
        let reader = MemberReader::new(
            Arc::clone(client),
            &vol.layout_volumes,
            &member,
            ReaderOpts::probe(),
            budget.clone(),
        )
        .map_err(|e| PlanError::refused_in(&vol.name, e.to_string()))?;
        Ok(Self::Member(reader))
    }

    pub fn open_concat(
        vols: &[Volume],
        name: &str,
        client: &Arc<Client>,
        cache: &Arc<Cache>,
        budget: &Budget,
    ) -> Result<Self, PlanError> {
        // Fast path: if every volume is a whole single layout, concat into one Layout so
        // SegmentReader uses `cache` (already holding segment 0 from Headers).
        let all_whole: Option<Vec<Arc<Layout>>> =
            vols.iter().map(Volume::is_whole_single_layout).collect();
        if let Some(layouts) = all_whole {
            let combined = Layout::concat(layouts.iter().map(Arc::as_ref))
                .map_err(|e| PlanError::refused_in(name, e.to_string()))?;
            let reader = SegmentReader::new(
                Arc::clone(client),
                Arc::new(combined),
                ReaderOpts::probe(),
                budget.clone(),
            )
            .with_cache(Arc::clone(cache));
            return Ok(Self::Segment(Box::new(reader)));
        }
        let mut combined_vols: Vec<Arc<Layout>> = Vec::new();
        let mut by_ptr: HashMap<usize, usize> = HashMap::new();
        let mut parts = Vec::new();
        for vol in vols {
            for part in &vol.parts {
                let layout = &vol.layout_volumes[part.volume];
                let ptr = Arc::as_ptr(layout) as usize;
                let idx = *by_ptr.entry(ptr).or_insert_with(|| {
                    let i = combined_vols.len();
                    combined_vols.push(Arc::clone(layout));
                    i
                });
                parts.push(Part {
                    volume: idx,
                    data: part.data.clone(),
                });
            }
        }
        let member = Member { parts, crypt: None };
        let reader = MemberReader::new(
            Arc::clone(client),
            &combined_vols,
            &member,
            ReaderOpts::probe(),
            budget.clone(),
        )
        .map_err(|e| PlanError::refused_in(name, e.to_string()))?;
        Ok(Self::Member(reader))
    }

    pub fn set_end(&mut self, end: u64) {
        match self {
            Self::Segment(r) => r.set_end(end),
            Self::Member(r) => r.set_end(end),
        }
    }

    pub async fn read_range(
        &mut self,
        offset: u64,
        len: u64,
        progress: &Progress,
    ) -> Result<Vec<u8>, PlanError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let end = offset.saturating_add(len);
        self.set_end(end);
        progress.request();
        let result = async {
            match self {
                Self::Segment(r) => read_exact_at(r, offset, len).await,
                Self::Member(r) => read_exact_at(r, offset, len).await,
            }
        }
        .await;
        progress.answer();
        result
    }
}

async fn read_exact_at<R: AsyncRead + AsyncSeek + Unpin>(
    reader: &mut R,
    offset: u64,
    len: u64,
) -> Result<Vec<u8>, PlanError> {
    reader
        .seek(SeekFrom::Start(offset))
        .await
        .map_err(io_to_plan_error)?;
    let cap = usize::try_from(len).map_err(|_| PlanError::refused("header too large"))?;
    let mut buf = vec![0u8; cap];
    let mut filled = 0;
    while filled < cap {
        let n = reader
            .read(&mut buf[filled..])
            .await
            .map_err(io_to_plan_error)?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    Ok(buf)
}

/// Converts an `io::Error` from `SegmentReader` / `MemberReader` into [`PlanError`].
pub(crate) fn io_to_plan_error(error: io::Error) -> PlanError {
    if let Some(nntp_err) = error
        .get_ref()
        .and_then(|e| e.source())
        .and_then(|s| s.downcast_ref::<nntp::Error>())
    {
        return nntp_to_plan_error(nntp_err);
    }
    PlanError::refused(error.to_string())
}

pub(crate) fn nntp_to_plan_error(error: &nntp::Error) -> PlanError {
    match error {
        nntp::Error::NotFound
        | nntp::Error::CrcMismatch { .. }
        | nntp::Error::Yenc(_)
        | nntp::Error::TooLarge
        | nntp::Error::InvalidArgument(_) => PlanError::refused(format!(
            "Missing articles: {error}. The NZB may be incomplete or expired."
        ))
        .because(Cause::Damaged),
        nntp::Error::Unavailable
        | nntp::Error::Io(_)
        | nntp::Error::Timeout
        | nntp::Error::Closed
        | nntp::Error::Protocol
        | nntp::Error::Status { .. }
        | nntp::Error::AuthRejected { .. }
        | nntp::Error::Tls(_)
        | nntp::Error::Repair(_) => PlanError::Unavailable(error.to_string()),
    }
}

/// Compacts `(Arc<Layout>, Part)` pairs into the distinct volumes + remapped `Vec<Part>`.
fn compact_member(slices: Vec<(Arc<Layout>, Part)>, crypt: Option<Crypt>) -> Source {
    let mut volumes = Vec::new();
    let mut by_ptr: HashMap<usize, usize> = HashMap::new();
    let mut parts = Vec::with_capacity(slices.len());
    for (layout, part) in slices {
        let ptr = Arc::as_ptr(&layout) as usize;
        let idx = *by_ptr.entry(ptr).or_insert_with(|| {
            let i = volumes.len();
            volumes.push(Arc::clone(&layout));
            i
        });
        parts.push(Part {
            volume: idx,
            data: part.data,
        });
    }
    Source::Member {
        volumes,
        member: Member { parts, crypt },
    }
}

struct RarMember {
    name: String,
    size: Option<u64>,
    stored: bool,
    encrypted: bool,
    /// How to decrypt it, from its first part: the parts are one cipher chain.
    crypt: Option<Encryption>,
    open: bool,
    slices: Vec<(Arc<Layout>, Part)>,
}

/// What an archive that no known password opens is refused with.
pub(crate) const SEALED: &str = "archive is encrypted, and the post has no password that opens it.";

pub(crate) fn encrypted_error(name: &str) -> PlanError {
    PlanError::refused_in(name, SEALED).because(Cause::Password)
}

fn compressed_error(name: &str, kind: &str) -> PlanError {
    PlanError::refused_in(
        name,
        format!(
            "compressed {kind} archives cannot be streamed; \
             only stored (uncompressed) archive contents are supported."
        ),
    )
    .because(Cause::Compressed)
}

/// Whether `entry` is an archive inside an encrypted one ([`Volume::from_source`]).
pub(crate) fn is_sealed_archive(entry: &PlannedEntry) -> bool {
    matches!(&entry.source, Source::Member { member, .. } if member.crypt.is_some())
        && entry
            .path
            .last()
            .is_some_and(|n| matches!(names::classify(n), Kind::Rar { .. } | Kind::SevenZip { .. }))
}

pub(crate) fn sealed_error(name: &str) -> PlanError {
    PlanError::refused_in(
        name,
        "an archive inside an encrypted archive cannot be streamed.",
    )
    .because(Cause::Compressed)
}

/// Runs `open` with each password of `keys` in turn, the last good one first, until one
/// opens the archives. Without a password, once: an archive that needs one is refused.
async fn with_passwords<T, F>(
    keys: &Keys,
    open: impl Fn(Option<usize>) -> F,
) -> Result<T, PlanError>
where
    F: Future<Output = Result<T, PlanError>>,
{
    let mut refusal = None;
    for password in keys.order() {
        keys.begin();
        match open(Some(password)).await {
            Err(e) if e.cause() == Some(Cause::Password) => refusal = Some(e),
            done => {
                if done.is_ok() {
                    keys.worked(password);
                }
                return done;
            }
        }
    }
    match refusal {
        Some(e) => Err(e),
        None => open(None).await,
    }
}

/// The key to read a stored member of `size` bytes with, whose ciphertext is `slices`.
/// When the archive has no check value for the password, the member's own first bytes
/// tell a wrong one.
async fn member_crypt(
    name: &str,
    size: u64,
    encryption: &Encryption,
    slices: &[(Arc<Layout>, Part)],
    password: Option<usize>,
    probe: Probe<'_>,
) -> Result<Crypt, PlanError> {
    let derived = probe.keys.derive(name, password, &encryption.kdf).await?;
    let crypt = Crypt {
        iv: encryption.iv(&derived),
        key: derived.key,
        size,
    };
    let held: u64 = slices.iter().map(|(_, p)| p.data.end - p.data.start).sum();
    if held < size.next_multiple_of(BLOCK as u64) {
        return Err(
            PlanError::refused_in(name, "archive volumes are missing or inconsistent")
                .because(Cause::Damaged),
        );
    }
    let checked = matches!(encryption.kdf, Kdf::Rar5 { check: Some(_), .. });
    if let (false, Some((need, valid))) = (checked, head_check(name)) {
        let Source::Member { volumes, member } =
            compact_member(slices.to_vec(), Some(crypt.clone()))
        else {
            unreachable!("compact_member makes a member");
        };
        let reader = MemberReader::new(
            Arc::clone(probe.client),
            &volumes,
            &member,
            ReaderOpts::probe(),
            probe.budget.clone(),
        )
        .map_err(|e| PlanError::refused_in(name, e.to_string()))?
        .with_cache(Arc::clone(probe.cache));
        let head = ProbeReader::Member(reader)
            .read_range(0, need.min(size), probe.progress)
            .await?;
        if !valid(&head) {
            return Err(encrypted_error(name));
        }
    }
    Ok(crypt)
}

/// The bytes a check of a file's start needs, and the check.
type HeadCheck = (u64, fn(&[u8]) -> bool);

/// How the content of a file called `name` begins: enough to tell the right password
/// from a wrong one. `None` when its kind has no such mark.
fn head_check(name: &str) -> Option<HeadCheck> {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name);
    if let Some(known) = signature(leaf) {
        return Some(known);
    }
    if matches!(
        names::classify(leaf),
        Kind::Rar { .. } | Kind::SevenZip { .. }
    ) {
        return Some((8, |b| detect(b).is_some()));
    }
    let (_, ext) = leaf.rsplit_once('.')?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "avi" | "wav" => (4, |b| b == b"RIFF"),
        "wmv" | "wma" => (4, |b| b == [0x30, 0x26, 0xB2, 0x75]),
        "mpg" | "mpeg" | "vob" => (3, |b| b == [0, 0, 1]),
        "flv" => (3, |b| b == b"FLV"),
        "ogm" | "ogg" | "oga" | "opus" => (4, |b| b == b"OggS"),
        "flac" => (4, |b| b == b"fLaC"),
        "mp3" => (3, |b| {
            b == b"ID3" || matches!(b, [0xFF, x, ..] if x & 0xE0 == 0xE0)
        }),
        "pdf" => (4, |b| b == b"%PDF"),
        "epub" | "kepub" => (2, |b| b == b"PK"),
        _ => return None,
    })
}

fn archive_error(name: &str, error: &crate::archive::Error) -> PlanError {
    match error {
        crate::archive::Error::WrongPassword => encrypted_error(name),
        other => PlanError::refused_in(name, other.to_string()).because(Cause::Damaged),
    }
}

async fn scan_rar<'a>(
    vol: &'a Volume,
    password: Option<usize>,
    probe: Probe<'_>,
) -> Result<(&'a Volume, rar::Volume, Vec<rar::Entry>), PlanError> {
    let mut reader = ProbeReader::open_volume(vol, probe.client, probe.cache, probe.budget)?;
    let mut scanner = rar::Scanner::new();
    let mut entries = Vec::new();
    let (mut at, mut buf) = (0u64, Vec::new());
    loop {
        match scanner
            .next(at, &buf)
            .map_err(|e| archive_error(&vol.name, &e))?
        {
            rar::Step::Need { offset, len } => {
                if offset >= vol.len {
                    break;
                }
                let have = buf.len() as u64;
                if offset == at && (have >= len || at + have >= vol.len) {
                    return Err(PlanError::refused_in(
                        &vol.name,
                        "RAR headers run past the end of the volume",
                    )
                    .because(Cause::Damaged));
                }
                let to_read = len.min(vol.len - offset);
                buf = reader.read_range(offset, to_read, probe.progress).await?;
                if buf.is_empty() {
                    return Err(
                        PlanError::refused_in(&vol.name, "RAR volume ended unexpectedly")
                            .because(Cause::Damaged),
                    );
                }
                at = offset;
            }
            rar::Step::Entry(entry) => entries.push(entry),
            rar::Step::Key(kdf) => {
                let derived = probe.keys.derive(&vol.name, password, &kdf).await?;
                scanner.add_key(kdf, derived);
            }
            rar::Step::End { .. } => break,
        }
    }
    let header = scanner.volume().clone();
    Ok((vol, header, entries))
}

pub(crate) async fn rar_set(
    vols: &[Volume],
    probe: Probe<'_>,
) -> Result<Vec<PlannedEntry>, PlanError> {
    with_passwords(probe.keys, |password| rar_set_with(vols, password, probe)).await
}

async fn rar_set_with(
    vols: &[Volume],
    password: Option<usize>,
    probe: Probe<'_>,
) -> Result<Vec<PlannedEntry>, PlanError> {
    let mut scans: Vec<(&Volume, rar::Volume, Vec<rar::Entry>)> = stream::iter(0..vols.len())
        .map(|i| scan_rar(&vols[i], password, probe))
        .buffered(CONCURRENCY)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;

    if scans.iter().all(|(_, v, _)| v.number.is_some()) {
        scans.sort_by_key(|(_, v, _)| v.number);
    }

    let mut members: Vec<RarMember> = Vec::new();
    let mut headless = HashSet::new();
    for (vol, _, entries) in &scans {
        for e in entries {
            let slices = vol.slice(e.data.clone())?;
            let opened = members
                .iter()
                .rposition(|m| e.split_before && m.open && m.name == e.name);
            let member = if let Some(i) = opened {
                &mut members[i]
            } else {
                if e.split_before {
                    headless.insert(members.len());
                }
                members.push(RarMember {
                    name: e.name.clone(),
                    size: e.size,
                    stored: true,
                    encrypted: false,
                    crypt: e.crypt.clone(),
                    open: false,
                    slices: Vec::new(),
                });
                members.last_mut().expect("pushed above")
            };
            member.slices.extend(slices);
            member.stored &= e.stored;
            member.encrypted |= e.encrypted;
            member.open = e.split_after;
            member.size = e.size.or(member.size);
        }
    }

    let mut out = Vec::new();
    for (i, m) in members.into_iter().enumerate() {
        if names::is_blocked(&m.name, probe.blocklist) {
            continue;
        }
        if m.open || headless.contains(&i) {
            let leaf = m.name.rsplit(['/', '\\']).next().unwrap_or(&m.name);
            if names::classify(leaf) == Kind::Plain && names::media_kind(leaf).is_none() {
                tracing::warn!(
                    member = %m.name,
                    reason = "RAR volumes are missing",
                    "leaving out incomplete archive member"
                );
                continue;
            }
            return Err(
                PlanError::refused_in(&m.name, "RAR volumes are missing").because(Cause::Damaged)
            );
        }
        let mut crypt = None;
        if m.encrypted {
            let Some(encryption) = &m.crypt else {
                // Older than AES: nothing here reads it.
                return Err(encrypted_error(&m.name));
            };
            if !m.stored {
                probe
                    .keys
                    .derive(&m.name, password, &encryption.kdf)
                    .await?;
                return Err(compressed_error(&m.name, "RAR"));
            }
            let Some(size) = m.size else {
                return Err(encrypted_error(&m.name));
            };
            crypt =
                Some(member_crypt(&m.name, size, encryption, &m.slices, password, probe).await?);
        }
        if !m.stored {
            return Err(compressed_error(&m.name, "RAR"));
        }
        let len: u64 = m
            .slices
            .iter()
            .map(|(_, p)| p.data.end - p.data.start)
            .sum();
        if crypt.is_none() && m.size.is_some_and(|size| size != len) {
            return Err(
                PlanError::refused_in(&m.name, "RAR volumes are missing or inconsistent")
                    .because(Cause::Damaged),
            );
        }
        let path = names::path_of(&m.name);
        if !path.is_empty() {
            out.push(PlannedEntry {
                path,
                source: compact_member(m.slices, crypt),
            });
        }
    }
    Ok(out)
}

pub(crate) async fn sevenzip_set(
    vols: &[Volume],
    numbers: &[u32],
    probe: Probe<'_>,
) -> Result<Vec<PlannedEntry>, PlanError> {
    if numbers.iter().enumerate().any(|(i, n)| *n as usize != i) {
        let name = vols.first().map_or("", |v| v.name.as_str());
        return Err(PlanError::refused_in(name, "7z volumes are missing").because(Cause::Damaged));
    }
    with_passwords(probe.keys, |password| {
        sevenzip_set_with(vols, password, probe)
    })
    .await
}

async fn sevenzip_set_with(
    vols: &[Volume],
    password: Option<usize>,
    probe: Probe<'_>,
) -> Result<Vec<PlannedEntry>, PlanError> {
    let name = vols.first().map_or_default(|v| v.name.clone());
    let starts: Vec<u64> = vols
        .iter()
        .scan(0u64, |start, v| {
            let s = *start;
            *start += v.len;
            Some(s)
        })
        .collect();
    let total = starts.last().zip(vols.last()).map_or(0, |(s, v)| s + v.len);

    let mut input = ProbeReader::open_concat(vols, &name, probe.client, probe.cache, probe.budget)?;
    let mut reader = sevenzip::Reader::new();
    let (mut at, mut buf) = (0u64, Vec::new());
    let entries = loop {
        match reader
            .next(at, &buf)
            .map_err(|e| archive_error(&name, &e))?
        {
            sevenzip::Step::Need { offset, len } => {
                if offset.saturating_add(len) > total || (offset == at && buf.len() as u64 >= len) {
                    return Err(PlanError::refused_in(
                        &name,
                        "7z headers point past the end of the archive",
                    )
                    .because(Cause::Damaged));
                }
                buf = input.read_range(offset, len, probe.progress).await?;
                if (buf.len() as u64) < len {
                    return Err(
                        PlanError::refused_in(&name, "7z archive ended unexpectedly")
                            .because(Cause::Damaged),
                    );
                }
                at = offset;
            }
            sevenzip::Step::Key(kdf) => {
                let derived = probe.keys.derive(&name, password, &kdf).await?;
                reader.add_key(kdf, derived);
            }
            sevenzip::Step::Done(entries) => break entries,
        }
    };

    let mut out = Vec::new();
    for e in entries {
        if names::is_blocked(&e.name, probe.blocklist) {
            continue;
        }
        if e.encrypted && password.is_none() {
            return Err(encrypted_error(&e.name));
        }
        let Some(range) = e.data else {
            return Err(compressed_error(&e.name, "7z"));
        };
        let mut slices = Vec::new();
        for (v, &start) in vols.iter().zip(&starts) {
            let end = start + v.len;
            if end <= range.start || start >= range.end {
                continue;
            }
            let local = range.start.max(start) - start..range.end.min(end) - start;
            slices.extend(v.slice(local)?);
        }
        let crypt = match &e.crypt {
            Some(encryption) => {
                Some(member_crypt(&e.name, e.size, encryption, &slices, password, probe).await?)
            }
            None => None,
        };
        let path = names::path_of(&e.name);
        if !path.is_empty() {
            out.push(PlannedEntry {
                path,
                source: compact_member(slices, crypt),
            });
        }
    }
    Ok(out)
}

/// Whether the sorted volume `numbers` start at 0 or 1 and leave none out.
pub(crate) fn contiguous(numbers: &[u32]) -> bool {
    numbers.first().is_none_or(|&n| n <= 1)
        && numbers
            .windows(2)
            .all(|w| w[0].checked_add(1) == Some(w[1]))
}

pub(crate) fn split_set(
    vols: Vec<Volume>,
    numbers: &[u32],
) -> Result<Option<PlannedEntry>, PlanError> {
    let Some(first) = vols.first() else {
        return Ok(None);
    };
    let name = first.name.clone();
    let Some((stem, _)) = name.rsplit_once('.') else {
        return Ok(None);
    };
    if !contiguous(numbers) {
        return Err(
            PlanError::refused_in(stem, "split file parts are missing").because(Cause::Damaged)
        );
    }
    let path = names::path_of(stem);
    if path.is_empty() {
        return Ok(None);
    }
    let layouts: Vec<Arc<Layout>> = vols.into_iter().flat_map(|v| v.layout_volumes).collect();
    let combined = Layout::concat(layouts.iter().map(Arc::as_ref))
        .map_err(|e| PlanError::refused_in(stem, e.to_string()))?;
    Ok(Some(PlannedEntry {
        path,
        source: Source::Plain {
            layout: Arc::new(combined),
        },
    }))
}

type Expanded<'a> = Pin<Box<dyn Future<Output = Result<Vec<PlannedEntry>, PlanError>> + Send + 'a>>;
type NestedSets = BTreeMap<(u8, Vec<String>, String), Vec<(u32, Volume)>>;

/// Expands nested stored RAR and 7z archives among `entries`, down to [`NESTED_DEPTH`].
pub(crate) fn expand<'a>(
    entries: Vec<PlannedEntry>,
    level: usize,
    probe: Probe<'a>,
) -> Expanded<'a> {
    Box::pin(async move {
        if level > NESTED_DEPTH {
            return Ok(entries);
        }
        let mut sets = NestedSets::new();
        let mut out = Vec::new();
        for entry in entries {
            let Some((leaf, dir)) = entry.path.split_last() else {
                continue;
            };
            let classified = match names::classify(leaf) {
                Kind::Rar { set, volume } => Some((0u8, set, volume)),
                Kind::SevenZip { set, volume } => Some((1u8, set, volume)),
                _ => None,
            };
            let Some((kind, set, n)) = classified else {
                out.push(entry);
                continue;
            };
            let Some(volume) = Volume::from_source(entry.path.join("/"), &entry.source) else {
                out.push(entry);
                continue;
            };
            let keep_as_archive = if kind == 0 {
                let mut reader =
                    ProbeReader::open_volume(&volume, probe.client, probe.cache, probe.budget)?;
                let head = reader
                    .read_range(0, 8.min(volume.len), probe.progress)
                    .await?;
                matches!(detect(&head), Some(Format::Rar4 | Format::Rar5))
            } else {
                true
            };
            if keep_as_archive {
                sets.entry((kind, dir.to_vec(), set))
                    .or_default()
                    .push((n, volume));
            } else {
                out.push(entry);
            }
        }
        if !sets.is_empty() {
            probe.progress.enter(Step::Archives, sets.len());
        }
        for ((kind, dir, _), mut members) in sets {
            members.sort_unstable_by_key(|(n, _)| *n);
            let numbers: Vec<u32> = members.iter().map(|(n, _)| *n).collect();
            let vols: Vec<Volume> = members.into_iter().map(|(_, v)| v).collect();
            let mut found = match kind {
                0 => rar_set(&vols, probe).await?,
                _ => sevenzip_set(&vols, &numbers, probe).await?,
            };
            for item in &mut found {
                item.path.splice(0..0, dir.iter().cloned());
            }
            out.extend(expand(found, level + 1, probe).await?);
        }
        Ok(out)
    })
}
