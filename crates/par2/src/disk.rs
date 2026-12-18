//! Verification and repair of files on disk, in bounded memory.
//!
//! [`Volumes`] scans PAR2 files: their metadata is kept in memory, their recovery rows
//! stay on disk. [`damage`] finds the slices of a file that differ from the set's
//! checksums, and [`rebuild`] writes the missing ones back into their files. The whole
//! set is worked on in stripes (the same few bytes of every slice at a time), so memory
//! does not grow with the slices, and each thread has stripes of its own.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufRead as _, BufReader, Read, Seek as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use md5::{Digest, Md5};

use crate::field::{Scale, FIELD};
use crate::repair::{check_cancel, invert, select};
use crate::{Error, Id, Reader, RepairSet, Slice, HEADER, MAGIC, MAX_PACKET, RECOVERY};

/// Metadata kept of one post's PAR2 files.
const MAX_METADATA: usize = 64 << 20;
/// Bytes hashed over the size of a PAR2 file: a hostile one can claim overlapping packets.
const HASHED_PER_BYTE: u64 = 4;
/// Slices one repair rebuilds: its matrix takes the cube of this.
pub const MAX_MISSING: usize = 4096;
const CHUNK: usize = 1 << 20;

/// Why a check or a repair on disk stopped.
#[derive(Debug, thiserror::Error)]
pub enum DiskError {
    #[error(transparent)]
    Par2(#[from] Error),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// One recovery row: where its data is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    set: Id,
    exponent: u32,
    size: u64,
    /// Index of its file in [`Volumes::paths`].
    path: usize,
    offset: u64,
}

/// The PAR2 files of a post.
#[derive(Default)]
pub struct Volumes {
    reader: Reader,
    /// The metadata packets read, by their MD5: every volume repeats them.
    seen: HashSet<Id>,
    rows: Vec<Row>,
    /// Set, exponent and size of each row: rows whose exponents differ by the field's
    /// order are one row.
    known: HashSet<(Id, u32, u64)>,
    paths: Vec<PathBuf>,
}

impl Volumes {
    /// Reads the packets of the PAR2 file at `path`. Damaged ones are skipped.
    pub fn add(&mut self, path: &Path, cancelled: &AtomicBool) -> Result<(), DiskError> {
        let file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut budget = length.saturating_mul(HASHED_PER_BYTE);
        let mut file = BufReader::with_capacity(CHUNK, file);
        let index = self.paths.len();
        self.paths.push(path.to_owned());
        let mut at = 0;
        while let Some(start) = find_magic(&mut file, at, cancelled)? {
            at = start + 1;
            let mut header = [0; HEADER];
            go_to(&mut file, start)?;
            if !read_whole(&mut file, &mut header)? {
                break;
            }
            let packet = u64::from_le_bytes(header[8..16].try_into().expect("8-byte slice"));
            let recovery = &header[48..64] == RECOVERY;
            let least = if recovery { HEADER + 4 } else { HEADER } as u64;
            if packet < least
                || packet % 4 != 0
                || packet > length - start
                || (!recovery && packet > MAX_PACKET as u64)
            {
                continue;
            }
            let Some(left) = budget.checked_sub(packet) else {
                return Ok(());
            };
            budget = left;
            let hash: Id = header[16..32].try_into().expect("16-byte slice");
            let set: Id = header[32..48].try_into().expect("16-byte slice");
            let mut md5 = Md5::new();
            md5.update(&header[32..]);
            if recovery {
                let mut exponent = [0; 4];
                file.read_exact(&mut exponent)?;
                md5.update(exponent);
                let size = packet - least;
                hash_into(&mut md5, &mut file, size, cancelled)?;
                if <Id>::from(md5.finalize()) != hash {
                    continue;
                }
                let exponent = u32::from_le_bytes(exponent);
                if self.known.insert((set, exponent % 65_535, size)) {
                    self.rows.push(Row {
                        set,
                        exponent,
                        size,
                        path: index,
                        offset: start + least,
                    });
                }
            } else if !self.seen.contains(&hash) {
                let mut whole = header.to_vec();
                whole.resize(
                    usize::try_from(packet).expect("checked against MAX_PACKET"),
                    0,
                );
                file.read_exact(&mut whole[HEADER..])?;
                md5.update(&whole[HEADER..]);
                if <Id>::from(md5.finalize()) != hash {
                    continue;
                }
                if !self.reader.push_bounded(&whole, MAX_METADATA) {
                    return Err(Error::Invalid("the metadata is too large").into());
                }
                self.seen.insert(hash);
            }
            at = start + packet;
        }
        Ok(())
    }

    /// The recovery sets whose file descriptions and checksums are complete, and that cost
    /// no more to check than their files.
    #[must_use]
    pub fn sets(&self) -> Vec<RepairSet<'_>> {
        self.reader
            .sets()
            .into_iter()
            .filter_map(|id| self.reader.repair_set(id).ok())
            .filter(|set| check_padding(set).is_ok())
            .collect()
    }

    /// How many recovery rows of `set` were read.
    #[must_use]
    pub fn recovery(&self, set: &RepairSet<'_>) -> usize {
        self.rows_of(set).count()
    }

    fn rows_of(&self, set: &RepairSet<'_>) -> impl Iterator<Item = &Row> {
        let (id, size) = (set.id(), set.slice_size() as u64);
        self.rows
            .iter()
            .filter(move |row| row.set == id && row.size == size)
    }
}

/// The offset of the next packet magic from `at` on. It reads on from the buffer of
/// `file`: a file can be full of magics that start no packet, so finding one must not
/// cost a read of the whole buffer.
fn find_magic(
    file: &mut BufReader<File>,
    at: u64,
    cancelled: &AtomicBool,
) -> Result<Option<u64>, DiskError> {
    let mut start = at;
    loop {
        stop_if(cancelled)?;
        go_to(file, start)?;
        let buf = file.fill_buf()?;
        if buf.is_empty() {
            return Ok(None);
        }
        let Some(first) = buf.iter().position(|&b| b == MAGIC[0]) else {
            start += buf.len() as u64;
            continue;
        };
        start += first as u64;
        go_to(file, start)?;
        // It may straddle two reads.
        let mut found = [0; MAGIC.len()];
        if !read_whole(file, &mut found)? {
            return Ok(None);
        }
        if found == *MAGIC {
            return Ok(Some(start));
        }
        start += 1;
    }
}

/// Goes to `at`, within the buffer when it is there.
fn go_to(file: &mut BufReader<File>, at: u64) -> io::Result<()> {
    let now = file.stream_position()?;
    let by = i64::try_from(i128::from(at) - i128::from(now));
    file.seek_relative(by.map_err(|_| io::ErrorKind::InvalidInput)?)
}

/// Fills `buf`; `false` when the file ends first.
fn read_whole(file: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    match file.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

fn hash_into(
    md5: &mut Md5,
    file: &mut impl Read,
    mut size: u64,
    cancelled: &AtomicBool,
) -> Result<(), DiskError> {
    let mut buf = vec![0; CHUNK];
    while size > 0 {
        stop_if(cancelled)?;
        let n = usize::try_from(size).map_or(CHUNK, |size| size.min(CHUNK));
        file.read_exact(&mut buf[..n])?;
        md5.update(&buf[..n]);
        size -= n as u64;
    }
    Ok(())
}

fn stop_if(cancelled: &AtomicBool) -> Result<(), Error> {
    check_cancel(&|| cancelled.load(Ordering::Relaxed))
}

/// `data.len()` bytes of `file` at `offset`; past its end they read as zeros.
fn read_at(file: &File, mut data: &mut [u8], mut offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::FileExt as _;
    #[cfg(windows)]
    use std::os::windows::fs::FileExt as _;
    while !data.is_empty() {
        #[cfg(unix)]
        let read = file.read_at(data, offset);
        #[cfg(windows)]
        let read = file.seek_read(data, offset);
        match read {
            Ok(0) => {
                data.fill(0);
                return Ok(());
            }
            Ok(n) => {
                data = &mut data[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn write_at(file: &File, data: &[u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt as _;
        file.write_all_at(data, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt as _;
        let (mut data, mut offset) = (data, offset);
        while !data.is_empty() {
            let n = file.seek_write(data, offset)?;
            data = &data[n..];
            offset += n as u64;
        }
        Ok(())
    }
}

/// The checksum of `length` bytes of `file` at `offset`, padded to `slice_size`.
fn checksum_at(
    file: &File,
    offset: u64,
    length: u64,
    slice_size: u64,
    buf: &mut [u8],
    cancelled: &AtomicBool,
) -> Result<Slice, DiskError> {
    let (mut md5, mut crc) = (Md5::new(), 0);
    let mut at = 0;
    while at < slice_size {
        stop_if(cancelled)?;
        let end = if at < length { length } else { slice_size };
        let n = usize::try_from(end - at).map_or(buf.len(), |left| left.min(buf.len()));
        if at < length {
            read_at(file, &mut buf[..n], offset + at)?;
        } else {
            buf[..n].fill(0);
        }
        md5.update(&buf[..n]);
        crc = crate::crc32(crc, &buf[..n]);
        at += n as u64;
    }
    Ok(Slice {
        md5: md5.finalize().into(),
        crc32: crc,
    })
}

/// Whether slice `index` of `file`, a file of `set`'s, has the checksum the set gives it.
fn slice_matches(
    set: &RepairSet<'_>,
    index: usize,
    file: &File,
    buf: &mut [u8],
    cancelled: &AtomicBool,
) -> Result<bool, DiskError> {
    let (_, range) = set.source(index).ok_or(Error::Invalid("slice index"))?;
    let inputs = set.inputs().ok_or(Error::Invalid("slice checksums"))?;
    let found = checksum_at(
        file,
        range.start,
        range.end - range.start,
        set.slice_size() as u64,
        buf,
        cancelled,
    )?;
    Ok(found == inputs[index].checksum)
}

/// The checksum of the whole slice `position` of `file`, to find the file it is of.
pub fn slice_checksum(
    file: &File,
    slice_size: u64,
    position: u64,
    cancelled: &AtomicBool,
) -> Result<Slice, DiskError> {
    let offset = position
        .checked_mul(slice_size)
        .ok_or(Error::Invalid("slice index"))?;
    checksum_at(
        file,
        offset,
        slice_size,
        slice_size,
        &mut vec![0; CHUNK],
        cancelled,
    )
}

/// Refuses a set whose last slices are mostly padding: hashing it would cost more than
/// the files.
fn check_padding(set: &RepairSet<'_>) -> Result<(), Error> {
    // The lengths are claims of any size: their sum can be more than a `u64` holds.
    let lengths = set.sources().iter().map(|s| u128::from(s.file.length));
    let data: u128 = lengths.sum();
    let padded = set.inputs().map_or(0, <[_]>::len) as u128 * set.slice_size() as u128;
    if padded.saturating_sub(data) > data.max(crate::repair::MAX_PADDING_BYTES.into()) {
        return Err(Error::Invalid("checksum padding exceeds limit"));
    }
    Ok(())
}

/// Runs `work` in `threads` threads (1 at least), each given its number. The first error
/// stops the others.
fn in_threads(
    threads: usize,
    cancelled: &AtomicBool,
    work: impl Fn(usize, &AtomicBool) -> Result<(), DiskError> + Sync,
) -> Result<(), DiskError> {
    let failed = AtomicBool::new(false);
    let results: Vec<Result<(), DiskError>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads.max(1))
            .map(|thread| {
                let (work, failed) = (&work, &failed);
                scope.spawn(move || {
                    let result = work(thread, failed);
                    if result.is_err() {
                        failed.store(true, Ordering::Relaxed);
                    }
                    result
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| match handle.join() {
                Ok(result) => result,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    });
    stop_if(cancelled)?;
    // A thread the first error stopped says "cancelled": the error is the other one.
    let mut errors: Vec<DiskError> = results.into_iter().filter_map(Result::err).collect();
    let first = errors
        .iter()
        .position(|e| !matches!(e, DiskError::Par2(Error::Cancelled)))
        .unwrap_or(0);
    if errors.is_empty() {
        return Ok(());
    }
    Err(errors.swap_remove(first))
}

/// Stops when the caller cancelled, or another thread failed.
fn go_on(cancelled: &AtomicBool, failed: &AtomicBool) -> Result<(), Error> {
    stop_if(cancelled)?;
    stop_if(failed)
}

/// The slices of `set` that its files do not hold, in order. `files` are the files of
/// [`RepairSet::sources`], `None` for one that is not there. `progress` counts the slices
/// checked.
pub fn damage(
    set: &RepairSet<'_>,
    files: &[Option<File>],
    threads: usize,
    cancelled: &AtomicBool,
    progress: &AtomicU64,
) -> Result<Vec<usize>, DiskError> {
    check_padding(set)?;
    let total = set.inputs().ok_or(Error::Invalid("slice checksums"))?.len();
    if files.len() != set.sources().len() {
        return Err(Error::Invalid("one file per source").into());
    }
    let next = AtomicU64::new(0);
    let lost = std::sync::Mutex::new(Vec::new());
    in_threads(threads.min(total), cancelled, |_, failed| {
        let mut buf = vec![0; CHUNK];
        loop {
            go_on(cancelled, failed)?;
            let index = usize::try_from(next.fetch_add(1, Ordering::Relaxed))
                .map_err(|_| Error::Invalid("slice index"))?;
            if index >= total {
                return Ok(());
            }
            let (source, _) = set.source(index).ok_or(Error::Invalid("slice index"))?;
            let intact = match &files[source] {
                Some(file) => slice_matches(set, index, file, &mut buf, cancelled)?,
                None => false,
            };
            if !intact {
                lost.lock().expect("lost slices").push(index);
            }
            progress.fetch_add(1, Ordering::Relaxed);
        }
    })?;
    let mut lost = lost.into_inner().expect("lost slices");
    lost.sort_unstable();
    Ok(lost)
}

/// How a repair may use the machine.
#[derive(Debug, Clone, Copy)]
pub struct Effort {
    pub threads: usize,
    /// Bytes of recovery data held at once, over all threads.
    pub memory: usize,
}

/// Rebuilds the `missing` slices of `set` (sorted) from the others and the recovery rows
/// of `volumes`, writes them into `files` (opened to read and write, one per source) and
/// checks them. `progress` grows by the number of slices of the set. Running it again after it stopped part way
/// is safe: only missing slices are written.
pub fn rebuild(
    volumes: &Volumes,
    set: &RepairSet<'_>,
    files: &[File],
    missing: &[usize],
    effort: Effort,
    cancelled: &AtomicBool,
    progress: &AtomicU64,
) -> Result<(), DiskError> {
    let inputs = set.inputs().ok_or(Error::Invalid("slice checksums"))?;
    if missing.is_empty() {
        return Ok(());
    }
    if missing.len() > MAX_MISSING {
        return Err(Error::Invalid("too many slices are missing").into());
    }
    if files.len() != set.sources().len()
        || missing.windows(2).any(|w| w[0] >= w[1])
        || missing.last().is_some_and(|&last| last >= inputs.len())
    {
        return Err(Error::Invalid("missing indices").into());
    }
    let stop = || cancelled.load(Ordering::Relaxed);
    let rows: Vec<&Row> = volumes.rows_of(set).collect();
    let offered: Vec<u32> = rows.iter().map(|row| row.exponent).collect();
    let selected = select(missing, &offered, &stop)?;
    let exponents: Vec<u32> = selected.iter().map(|&i| offered[i]).collect();
    let inverse = invert(missing, &exponents, &stop)?;
    let mut parity: Vec<(File, u64)> = Vec::with_capacity(selected.len());
    let mut opened: Vec<Option<File>> = volumes.paths.iter().map(|_| None).collect();
    for &i in &selected {
        let slot = &mut opened[rows[i].path];
        let file = match slot {
            Some(file) => file.try_clone()?,
            None => {
                let file = File::open(&volumes.paths[rows[i].path])?;
                slot.insert(file).try_clone()?
            }
        };
        parity.push((file, rows[i].offset));
    }

    let count = missing.len();
    let slice_size = set.slice_size();
    // Each thread holds a stripe of every row, one of the input and one of the output.
    let per_stripe = effort.threads.max(1) * (count + 2);
    let stripe = (effort.memory / per_stripe)
        .clamp(4 << 10, CHUNK)
        .next_multiple_of(4)
        .min(slice_size);
    let stripes = slice_size.div_ceil(stripe);
    let next = AtomicU64::new(0);
    let done = AtomicU64::new(0);
    in_threads(effort.threads.min(stripes), cancelled, |_, failed| {
        let mut sums = vec![0u8; count * stripe];
        let mut data = vec![0u8; stripe];
        loop {
            go_on(cancelled, failed)?;
            let at = next.fetch_add(1, Ordering::Relaxed) as usize * stripe;
            if at >= slice_size {
                return Ok(());
            }
            let width = stripe.min(slice_size - at);
            for ((file, offset), sum) in parity.iter().zip(sums.chunks_mut(stripe)) {
                read_at(file, &mut sum[..width], offset + at as u64)?;
            }
            for (index, input) in inputs.iter().enumerate() {
                if input.length <= at || missing.binary_search(&index).is_ok() {
                    continue;
                }
                go_on(cancelled, failed)?;
                let (source, range) = set.source(index).ok_or(Error::Invalid("slice index"))?;
                let n = width.min(input.length - at);
                read_at(&files[source], &mut data[..n], range.start + at as u64)?;
                for (&exponent, sum) in exponents.iter().zip(sums.chunks_mut(stripe)) {
                    let coefficient = FIELD.pow(FIELD.constants[index], exponent);
                    Scale::new(coefficient).add(&mut sum[..width], &data[..n]);
                }
            }
            for (position, &index) in missing.iter().enumerate() {
                let length = inputs[index].length;
                if length <= at {
                    continue;
                }
                go_on(cancelled, failed)?;
                data[..width].fill(0);
                let weights = &inverse[position * count..(position + 1) * count];
                for (&coefficient, sum) in weights.iter().zip(sums.chunks(stripe)) {
                    Scale::new(coefficient).add(&mut data[..width], &sum[..width]);
                }
                let (source, range) = set.source(index).ok_or(Error::Invalid("slice index"))?;
                let n = width.min(length - at);
                write_at(&files[source], &data[..n], range.start + at as u64)?;
            }
            let before = done.fetch_add(1, Ordering::Relaxed);
            let slices = |stripe| stripe * inputs.len() as u64 / stripes as u64;
            progress.fetch_add(slices(before + 1) - slices(before), Ordering::Relaxed);
        }
    })?;

    let mut buf = vec![0; CHUNK];
    for &index in missing {
        let (source, _) = set.source(index).ok_or(Error::Invalid("slice index"))?;
        if !slice_matches(set, index, &files[source], &mut buf, cancelled)? {
            return Err(Error::Slice {
                index,
                reason: "reconstructed checksum mismatch",
            }
            .into());
        }
    }
    Ok(())
}
