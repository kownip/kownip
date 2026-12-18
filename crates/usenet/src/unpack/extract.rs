//! The archives of a post on disk, and what is worth importing of them.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rars::{ArchiveReadOptions, ErrorKind};
use sevenz_rust2::{Error as SevenZipError, Password};

use super::{Control, Fault, Limits, Posted, UnpackError};
use crate::password::Passwords;
use crate::plan::archive::{contiguous, NESTED_DEPTH, SEALED};
use crate::plan::names::{self, Kind};
use crate::plan::{
    filter_entries, kind_of, only_nested_nzbs, signature, Found, NOTHING_PLAYABLE, ONLY_NZB,
};

const CHUNK: usize = 1 << 20;

/// One file on disk with the name it has in the post.
#[derive(Debug, Clone)]
struct Entry {
    path: Vec<String>,
    disk: PathBuf,
    size: u64,
}

impl Found for Entry {
    fn path(&self) -> &[String] {
        &self.path
    }

    fn size(&self) -> u64 {
        self.size
    }
}

/// What a post on disk holds for the library.
#[derive(Debug)]
pub struct Unpacked {
    files: Vec<Entry>,
    /// The passwords that opened an archive of it.
    pub passwords: Passwords,
}

impl Unpacked {
    /// The bytes of all files.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }

    /// Moves the files to their names under the folder `ready`, which is there only once
    /// it holds all of them, synced.
    pub fn stage(&self, ready: &Path) -> Result<(), UnpackError> {
        let part = ready.with_extension("part");
        for old in [&part, ready] {
            match std::fs::remove_dir_all(old) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        std::fs::create_dir_all(&part)?;
        for file in &self.files {
            let target = part.join(file.path.iter().collect::<PathBuf>());
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir)?;
            }
            File::open(&file.disk)?.sync_all()?;
            std::fs::rename(&file.disk, &target)?;
        }
        Ok(std::fs::rename(&part, ready)?)
    }
}

/// Unpacks the archives among `posted` into the new folder `out` and picks the files to
/// import, named after `release` where their own names say nothing.
pub fn unpack(
    posted: &[Posted],
    out: &Path,
    release: &str,
    passwords: &Passwords,
    limits: &Limits,
    ctl: &Control,
) -> Result<Unpacked, UnpackError> {
    std::fs::create_dir(out)?;
    ctl.expect(0);
    let mut work = Unpacker {
        out,
        limits: *limits,
        bytes_left: 0,
        written: 0,
        passwords,
        opened: Passwords::default(),
        ctl,
    };
    let mut entries = Vec::new();
    for file in posted {
        let name = file.name();
        if !file.holes.is_empty() {
            if file.is_needed() && names::classify(name) != Kind::Par2 {
                let reason = "Missing articles on every provider.";
                return Err(UnpackError::new(Fault::Damaged, reason).of(name));
            }
            continue;
        }
        let path = names::path_of(name);
        if names::classify(name) == Kind::Par2 || path.is_empty() {
            continue;
        }
        entries.push(Entry {
            path,
            disk: file.path.clone(),
            size: std::fs::metadata(&file.path)?.len(),
        });
    }
    let size: u64 = entries.iter().map(|entry| entry.size).sum();
    work.bytes_left = size
        .saturating_mul(limits.ratio)
        .saturating_add(limits.bytes);
    let entries = work.expand(entries, 0)?;
    if only_nested_nzbs(&entries, &[]) {
        return Err(UnpackError::new(Fault::Unusable, ONLY_NZB));
    }
    let mut files = filter_entries(entries, &[]);
    if !files.iter().any(Found::is_media) {
        return Err(UnpackError::new(Fault::Unusable, NOTHING_PLAYABLE));
    }
    let mut paths: Vec<Vec<String>> = files.iter().map(|file| file.path.clone()).collect();
    names::deobfuscate(&mut paths, release);
    names::dedup_paths(&mut paths);
    for (file, path) in files.iter_mut().zip(paths) {
        file.path = path;
        check_type(file)?;
    }
    Ok(Unpacked {
        files,
        passwords: work.opened,
    })
}

/// Refuses a media file that is not of the type its name says.
fn check_type(file: &Entry) -> Result<(), UnpackError> {
    let name = file.path.join("/");
    let Some((need, valid)) = signature(&name) else {
        return Ok(());
    };
    let mut head = Vec::new();
    File::open(&file.disk)?.take(need).read_to_end(&mut head)?;
    if valid(&head) {
        return Ok(());
    }
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    let reason = format!("not a valid {ext} file");
    Err(UnpackError::new(Fault::Unusable, reason).of(&name))
}

/// A set of volumes: its type, its folder in the post and its name.
type Sets = BTreeMap<(u8, Vec<String>, String), Vec<(u32, Entry)>>;

struct Unpacker<'a> {
    out: &'a Path,
    limits: Limits,
    /// What the [`Limits`] leave.
    bytes_left: u64,
    /// Files made in `out`; each is named by its number.
    written: usize,
    passwords: &'a Passwords,
    opened: Passwords,
    ctl: &'a Control,
}

impl Unpacker<'_> {
    /// `entries` with the archives among them replaced by what they hold, down to
    /// [`NESTED_DEPTH`].
    fn expand(&mut self, entries: Vec<Entry>, level: usize) -> Result<Vec<Entry>, UnpackError> {
        if level > NESTED_DEPTH {
            return Ok(entries);
        }
        let mut sets = Sets::new();
        let mut found = Vec::new();
        for entry in entries {
            let Some((leaf, dir)) = entry.path.split_last() else {
                continue;
            };
            let mut head = Vec::new();
            File::open(&entry.disk)?.take(16).read_to_end(&mut head)?;
            // A posted file can hide its type behind any name; a member of an archive whose
            // name is not an archive's is kept as it is.
            let kind = match names::classify(leaf) {
                Kind::Plain if level > 0 => Kind::Plain,
                _ => kind_of(leaf, Some(&head)),
            };
            let (kind, set, volume) = match kind {
                Kind::Rar { set, volume } => (0, set, volume),
                Kind::SevenZip { set, volume } => (1, set, volume),
                Kind::Split { set, volume } => (2, set, volume),
                Kind::Par2 | Kind::Plain => {
                    found.push(entry);
                    continue;
                }
            };
            sets.entry((kind, dir.to_vec(), set))
                .or_default()
                .push((volume, entry));
        }
        for ((kind, dir, _), mut volumes) in sets {
            volumes.sort_by_key(|(number, _)| *number);
            let numbers: Vec<u32> = volumes.iter().map(|(number, _)| *number).collect();
            let volumes: Vec<Entry> = volumes.into_iter().map(|(_, entry)| entry).collect();
            let name = volumes[0].path.join("/");
            if kind != 0 && !contiguous(&numbers) {
                let reason = "parts of the file are missing";
                return Err(UnpackError::new(Fault::Damaged, reason).of(&name));
            }
            let mut members = match kind {
                0 => self.with_passwords(|work, password| work.rar(&volumes, password)),
                1 => self.with_passwords(|work, password| work.sevenzip(&volumes, password)),
                _ => self.join(&volumes).map(|whole| vec![whole]),
            }
            .map_err(|e| e.of(&name))?;
            // A nested archive is not needed any more; the posted ones stay for a repair.
            for volume in volumes.iter().filter(|v| v.disk.starts_with(self.out)) {
                std::fs::remove_file(&volume.disk)?;
            }
            for member in &mut members {
                member.path.splice(0..0, dir.iter().cloned());
            }
            found.extend(self.expand(members, level + 1)?);
        }
        Ok(found)
    }

    /// Runs `open` without a password, then with each one, until one opens the archive.
    fn with_passwords(
        &mut self,
        mut open: impl FnMut(&mut Self, Option<&str>) -> Result<Vec<Entry>, UnpackError>,
    ) -> Result<Vec<Entry>, UnpackError> {
        let passwords = self.passwords;
        let (written, bytes_left) = (self.written, self.bytes_left);
        // What opened one archive of the post most likely opens the next.
        let known = self.opened.clone().and(passwords);
        let mut failure = None;
        for password in std::iter::once(None).chain(known.reveal().map(Some)) {
            match open(self, password) {
                Ok(entries) => {
                    if let Some(password) = password {
                        self.opened.push(password);
                    }
                    return Ok(entries);
                }
                // A wrong password can also show as damage.
                Err(e)
                    if e.fault == Fault::Password
                        || (password.is_some() && e.fault == Fault::Damaged) =>
                {
                    if e.fault == Fault::Damaged {
                        failure = Some(UnpackError::new(
                            Fault::Damaged,
                            "archive is damaged, or no known password opens it",
                        ));
                    }
                }
                Err(e) => return Err(e),
            }
            for number in written..self.written {
                match std::fs::remove_file(self.out.join(number.to_string())) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
            }
            (self.written, self.bytes_left) = (written, bytes_left);
        }
        Err(failure.unwrap_or_else(|| UnpackError::new(Fault::Password, SEALED)))
    }

    /// Admits an archive that says it holds `files` files of `bytes` bytes.
    fn admit(&mut self, files: usize, bytes: u64) -> Result<(), UnpackError> {
        if files > self.limits.files.saturating_sub(self.written) {
            return Err(UnpackError::new(
                Fault::Unusable,
                "the archives hold too many files",
            ));
        }
        self.bytes_left = self.bytes_left.checked_sub(bytes).ok_or_else(|| {
            UnpackError::new(
                Fault::Unusable,
                "the archives unpack to far more than the post holds",
            )
        })?;
        self.limits.check_space(self.out, bytes)?;
        self.ctl.total.fetch_add(bytes, Ordering::Relaxed);
        Ok(())
    }

    /// The file the member called `name` goes to; `None` when it is not worth keeping.
    fn place(&mut self, name: &str) -> Option<Entry> {
        let path = names::path_of(name);
        if path.last().is_none_or(|leaf| names::is_blocked(leaf, &[])) {
            return None;
        }
        let disk = self.out.join(self.written.to_string());
        self.written += 1;
        Some(Entry {
            path,
            disk,
            size: 0,
        })
    }

    /// `volumes` joined to one file.
    fn join(&mut self, volumes: &[Entry]) -> Result<Entry, UnpackError> {
        let bytes = volumes.iter().map(|v| v.size).sum();
        self.admit(1, bytes)?;
        let name = volumes[0].path.last().expect("a set has a name");
        let stem = name
            .rsplit_once('.')
            .map_or(name.as_str(), |(stem, _)| stem);
        let mut whole = self
            .place(stem)
            .ok_or_else(|| UnpackError::new(Fault::Unusable, NOTHING_PLAYABLE))?;
        whole.size = bytes;
        let mut source = Joined::open(volumes, self.ctl)?;
        let mut file = File::create_new(&whole.disk)?;
        copy(&mut source, &mut file, self.ctl)?;
        Ok(whole)
    }

    fn rar(
        &mut self,
        volumes: &[Entry],
        password: Option<&str>,
    ) -> Result<Vec<Entry>, UnpackError> {
        let options = ArchiveReadOptions::with_optional_password(password.map(str::as_bytes))
            .with_cancellation(&self.ctl.rar)
            .with_max_header_count(self.limits.files as u64 * 4)
            .with_max_header_bytes(64 << 20)
            .with_max_rar50_dictionary_bytes(self.limits.dictionary)
            .with_threads(self.limits.threads);
        let mut archives = Vec::with_capacity(volumes.len());
        for volume in volumes {
            self.ctl.check()?;
            let archive = rars::ArchiveReader::read_path_with_options(&volume.disk, options);
            archives.push(archive.map_err(rar_error)?);
        }
        if archives.iter().all(|a| a.volume_index().is_some()) {
            archives.sort_by_key(rars::Archive::volume_index);
        }
        let missing = || UnpackError::new(Fault::Damaged, "RAR volumes are missing");
        let ends = archives
            .last()
            .is_some_and(|a| a.has_next_volume() != Some(true));
        if !ends || archives[0].is_first_volume() == Some(false) {
            return Err(missing());
        }
        let members = rars::volume_members(&archives).map_err(rar_error)?;
        let files = members.iter().filter(|m| !m.meta.is_directory);
        let bytes = files
            .clone()
            .map(|m| m.meta.unpacked_size)
            .fold(0, u64::saturating_add);
        self.admit(files.count(), bytes)?;

        // The unpacker owns its writers, so what they see comes back through here.
        let state: Arc<Mutex<Written>> = Arc::default();
        let mut placed: Vec<Entry> = Vec::new();
        let result = rars::extract_volumes_to_with_options(
            &archives,
            options.with_max_total_output_bytes(bytes),
            |member| {
                if member.is_directory {
                    return Ok(Box::new(io::sink()));
                }
                let entry = self.place(&member.name_lossy());
                let file = entry
                    .as_ref()
                    .map(|e| File::create_new(&e.disk))
                    .transpose();
                let file = file.map_err(|e| note(&state, e))?;
                let writer = MemberWriter {
                    entry: entry.is_some().then_some(placed.len()),
                    file,
                    state: Arc::clone(&state),
                    done: Arc::clone(&self.ctl.done),
                };
                placed.extend(entry);
                Ok(Box::new(writer))
            },
        );
        let mut state = state.lock().expect("written");
        if let Some(error) = state.error.take() {
            return Err(error.into());
        }
        result.map_err(rar_error)?;
        for (entry, size) in placed.iter_mut().zip(state.sizes.drain(..)) {
            entry.size = size;
        }
        Ok(placed)
    }

    fn sevenzip(
        &mut self,
        volumes: &[Entry],
        password: Option<&str>,
    ) -> Result<Vec<Entry>, UnpackError> {
        let source = Joined::open(volumes, self.ctl)?;
        let memory = usize::try_from(self.limits.dictionary / 1024).unwrap_or(usize::MAX);
        let ctl = self.ctl;
        let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
            io::BufReader::with_capacity(CHUNK, source),
            password.map_or_else(Password::empty, Password::new),
            memory,
        )
        .map_err(|e| sevenzip_error(&e, password, ctl))?;
        let files = reader.archive().files.iter().filter(|f| !f.is_directory);
        let bytes = files.clone().map(|f| f.size).fold(0, u64::saturating_add);
        self.admit(files.count(), bytes)?;

        let mut placed = Vec::new();
        // An error of our own disk, which the unpacker would hand back as its own.
        let mut failure: Option<UnpackError> = None;
        let result = reader.for_each_entries(|member, data| {
            if member.is_directory || member.is_anti_item || is_link(member) {
                return Ok(true);
            }
            // What a member's reader has left is read and checked by the unpacker.
            let Some(mut entry) = self.place(&member.name) else {
                return Ok(true);
            };
            let written = File::create_new(&entry.disk)
                .map_err(CopyError::Write)
                .and_then(|mut file| pump(data, &mut file, ctl));
            match written {
                Ok(size) => {
                    entry.size = size;
                    placed.push(entry);
                    Ok(true)
                }
                Err(CopyError::Read(e)) => Err(e.into()),
                Err(CopyError::Write(e)) => {
                    failure = Some(e.into());
                    Err(io::Error::other("stopped").into())
                }
            }
        });
        if let Some(error) = failure {
            return Err(error);
        }
        result.map_err(|e| sevenzip_error(&e, password, ctl))?;
        Ok(placed)
    }
}

/// Whether a 7z member is a symbolic link: its attributes are a Unix mode, or a Windows
/// reparse point.
fn is_link(member: &sevenz_rust2::ArchiveEntry) -> bool {
    const UNIX: u32 = 0x8000;
    const REPARSE_POINT: u32 = 0x400;
    let attributes = member.windows_attributes;
    member.has_windows_attributes
        && (attributes & REPARSE_POINT != 0
            || (attributes & UNIX != 0 && (attributes >> 16) & 0o170_000 == 0o120_000))
}

/// What the writers of a RAR extraction did.
#[derive(Default)]
struct Written {
    /// The bytes of each file, in the order they were placed.
    sizes: Vec<u64>,
    /// The first error of the disk.
    error: Option<io::Error>,
}

/// Keeps `error` as the reason, and answers the one the unpacker is stopped with.
fn note(state: &Mutex<Written>, error: io::Error) -> io::Error {
    state.lock().expect("written").error.get_or_insert(error);
    io::Error::other("stopped")
}

/// Writes one RAR member to its file, or drops it.
struct MemberWriter {
    /// Its place among the files; `None` for a member that is not kept.
    entry: Option<usize>,
    file: Option<File>,
    state: Arc<Mutex<Written>>,
    done: Arc<AtomicU64>,
}

impl Write for MemberWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.done.fetch_add(data.len() as u64, Ordering::Relaxed);
        let (Some(file), Some(entry)) = (&mut self.file, self.entry) else {
            return Ok(data.len());
        };
        file.write_all(data).map_err(|e| note(&self.state, e))?;
        let mut state = self.state.lock().expect("written");
        if state.sizes.len() <= entry {
            state.sizes.resize(entry + 1, 0);
        }
        state.sizes[entry] += data.len() as u64;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Files read as one, until the job is cancelled.
struct Joined<'a> {
    parts: Vec<(File, u64)>,
    at: u64,
    length: u64,
    ctl: &'a Control,
}

impl<'a> Joined<'a> {
    fn open(volumes: &[Entry], ctl: &'a Control) -> io::Result<Self> {
        let mut parts = Vec::with_capacity(volumes.len());
        for volume in volumes {
            parts.push((File::open(&volume.disk)?, volume.size));
        }
        Ok(Self {
            length: parts.iter().map(|(_, length)| length).sum(),
            parts,
            at: 0,
            ctl,
        })
    }
}

impl Read for Joined<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.ctl.check().is_err() {
            return Err(io::Error::other("cancelled"));
        }
        let mut start = 0;
        for (file, length) in &mut self.parts {
            if self.at < start + *length {
                let within = self.at - start;
                let room = usize::try_from(*length - within).unwrap_or(usize::MAX);
                let room = room.min(buf.len());
                file.seek(SeekFrom::Start(within))?;
                let n = file.read(&mut buf[..room])?;
                self.at += n as u64;
                return Ok(n);
            }
            start += *length;
        }
        Ok(0)
    }
}

impl Seek for Joined<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.length.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

enum CopyError {
    Read(io::Error),
    Write(io::Error),
}

/// Copies `source` to its end, counting the bytes as done.
fn pump(
    source: &mut (impl Read + ?Sized),
    file: &mut File,
    ctl: &Control,
) -> Result<u64, CopyError> {
    let mut buf = vec![0; CHUNK];
    let mut copied = 0;
    loop {
        let n = match source.read(&mut buf) {
            Ok(0) => return Ok(copied),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(CopyError::Read(e)),
        };
        file.write_all(&buf[..n]).map_err(CopyError::Write)?;
        copied += n as u64;
        ctl.done.fetch_add(n as u64, Ordering::Relaxed);
    }
}

fn copy(source: &mut Joined<'_>, file: &mut File, ctl: &Control) -> Result<(), UnpackError> {
    match pump(source, file, ctl) {
        Ok(_) => Ok(()),
        Err(_) if ctl.check().is_err() => Err(UnpackError::cancelled()),
        Err(CopyError::Read(e) | CopyError::Write(e)) => Err(e.into()),
    }
}

fn rar_error(error: rars::Error) -> UnpackError {
    let (fault, reason) = match error.kind() {
        ErrorKind::Cancelled => return UnpackError::cancelled(),
        ErrorKind::PasswordRequired | ErrorKind::BadPassword => (Fault::Password, SEALED),
        ErrorKind::ResourceLimit => (
            Fault::Unusable,
            "the archive needs more memory or space than it may take",
        ),
        ErrorKind::UnsupportedFormat | ErrorKind::UnsupportedFeature => (
            Fault::Unusable,
            "the archive uses a compression that is not supported",
        ),
        _ => (Fault::Damaged, "the archive is damaged"),
    };
    tracing::debug!(%error, "unpacking a RAR archive failed");
    UnpackError::new(fault, reason)
}

fn sevenzip_error(error: &SevenZipError, password: Option<&str>, ctl: &Control) -> UnpackError {
    if ctl.check().is_err() {
        return UnpackError::cancelled();
    }
    tracing::debug!(%error, "unpacking a 7z archive failed");
    let (fault, reason) = match error {
        SevenZipError::PasswordRequired => (Fault::Password, SEALED),
        SevenZipError::MaybeBadPassword(_) if password.is_some() => (Fault::Password, SEALED),
        SevenZipError::MaxMemLimited { .. }
        | SevenZipError::EntryLimitExceeded { .. }
        | SevenZipError::TotalSizeLimitExceeded { .. } => (
            Fault::Unusable,
            "the archive needs more memory or space than it may take",
        ),
        SevenZipError::UnsupportedCompressionMethod(_)
        | SevenZipError::Unsupported(_)
        | SevenZipError::ExternalUnsupported
        | SevenZipError::UnsupportedVersion { .. } => (
            Fault::Unusable,
            "the archive uses a compression that is not supported",
        ),
        _ => (Fault::Damaged, "the archive is damaged"),
    };
    UnpackError::new(fault, reason)
}
