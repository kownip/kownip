//! PAR2 repair of the posted files, in place.

use std::fs::{File, OpenOptions};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use moss_par2::disk::{damage, rebuild, slice_checksum, Effort, Volumes, MAX_MISSING};
use moss_par2::{Id, RepairSet};

use super::{Control, Fault, Limits, Posted, UnpackError};

/// Slices of a file compared to find the PAR2 file it is, when its start is missing.
const PROBES: usize = 3;

/// The PAR2 files of a post read so far, and what they say about its files.
#[derive(Default)]
pub struct Repair {
    volumes: Volumes,
    damaged: Vec<Damaged>,
}

/// A recovery set whose files are not whole.
struct Damaged {
    set: Id,
    /// The file of each of the set's sources.
    paths: Vec<PathBuf>,
    missing: Vec<usize>,
}

impl Repair {
    /// Reads the PAR2 file at `path`; damaged packets in it are skipped.
    pub fn add(&mut self, path: &Path, ctl: &Control) -> Result<(), UnpackError> {
        Ok(self.volumes.add(path, &ctl.cancelled)?)
    }

    /// How many recovery sets the PAR2 files read so far describe.
    #[must_use]
    pub fn sets(&self) -> usize {
        self.volumes.sets().len()
    }

    /// Gives each file of `posted` the name its PAR2 set has for it.
    pub fn name(&self, posted: &mut [Posted], ctl: &Control) -> Result<(), UnpackError> {
        for set in self.volumes.sets() {
            match_files(&set, posted, ctl)?;
        }
        Ok(())
    }

    /// Reads `posted` whole and finds what is missing: the holes of its files are what
    /// the checksums say from here on. A file of a set that was not posted is made in
    /// `dir`, full of zeros, and added to `posted`.
    pub fn check(
        &mut self,
        posted: &mut Vec<Posted>,
        dir: &Path,
        limits: &Limits,
        ctl: &Control,
    ) -> Result<(), UnpackError> {
        let sets = self.volumes.sets();
        let slices = |set: &RepairSet<'_>| set.inputs().map_or(0, <[_]>::len) as u64;
        // Each slice is checked, then may be read again to rebuild others.
        ctl.expect(sets.iter().map(|set| 2 * slices(set)).sum());
        let mut damaged = Vec::new();
        // The files grow to the lengths the sets claim, which nothing proves: a slice of
        // zeros is whole without any data.
        let size = |file: &Posted| Ok::<_, std::io::Error>(std::fs::metadata(&file.path)?.len());
        let mut room = limits.bytes;
        for file in posted.iter() {
            room = room.saturating_add(size(file)?.saturating_mul(limits.ratio));
        }
        let mut grown = 0u64;
        for set in &sets {
            let matched = match_files(set, posted, ctl)?;
            for (source, found) in set.sources().iter().zip(&matched) {
                let have = found.map_or(Ok(0), |i| size(&posted[i]))?;
                grown = grown.saturating_add(source.file.length.saturating_sub(have));
            }
            if grown > room {
                return Err(UnpackError::new(
                    Fault::Unusable,
                    "the PAR2 files describe far more than the post holds",
                ));
            }
            limits.check_space(dir, grown)?;
            let files = matched
                .iter()
                .map(|found| found.map(|i| File::open(&posted[i].path)).transpose())
                .collect::<Result<Vec<_>, _>>()?;
            let missing = damage(set, &files, limits.threads, &ctl.cancelled, &ctl.done)?;
            let mut paths = Vec::with_capacity(matched.len());
            for (source, found) in set.sources().iter().zip(matched) {
                let length = source.file.length;
                let holes: Vec<_> = missing
                    .iter()
                    .filter(|&slice| source.slices.contains(slice))
                    .filter_map(|&slice| Some(set.source(slice)?.1))
                    .collect();
                let i = match found.or_else(|| lost_file(posted, &source.file.name)) {
                    Some(i) => i,
                    None => {
                        posted.push(Posted {
                            path: dir.join(format!("par2-{}", posted.len())),
                            subject: String::new(),
                            yenc: None,
                            par2: None,
                            holes: Vec::new(),
                        });
                        posted.len() - 1
                    }
                };
                let file = &mut posted[i];
                if found.is_none() {
                    // Nothing of it was posted, so its names may be another file's.
                    file.subject.clone_from(&source.file.name);
                    file.par2 = Some(source.file.name.clone());
                    File::create(&file.path)?;
                }
                // The checksums cover the whole file: bytes after it are padding.
                open(&file.path)?.set_len(length)?;
                file.holes = holes;
                paths.push(file.path.clone());
            }
            if missing.is_empty() {
                continue;
            }
            damaged.push(Damaged {
                set: set.id(),
                paths,
                missing,
            });
        }
        self.damaged = damaged;
        Ok(())
    }

    /// How many recovery slices more the files need, at least. `None` when no number of
    /// them helps: too much is missing for one repair.
    #[must_use]
    pub fn short_of(&self) -> Option<usize> {
        let sets = self.volumes.sets();
        let mut short = 0;
        for damaged in &self.damaged {
            if damaged.missing.len() > MAX_MISSING {
                return None;
            }
            let have = sets
                .iter()
                .find(|set| set.id() == damaged.set)
                .map_or(0, |set| self.volumes.recovery(set));
            short += damaged.missing.len().saturating_sub(have);
        }
        Some(short)
    }

    /// Rebuilds what [`Self::check`] found missing, as far as the recovery data goes.
    /// Fails when a file the import needs stays damaged.
    pub fn run(
        &mut self,
        posted: &mut [Posted],
        limits: &Limits,
        ctl: &Control,
    ) -> Result<(), UnpackError> {
        let effort = Effort {
            threads: limits.threads,
            memory: limits.repair_memory,
        };
        let (mut missing, mut have) = (0, 0);
        for damaged in &self.damaged {
            let sets = self.volumes.sets();
            let Some(set) = sets.iter().find(|set| set.id() == damaged.set) else {
                continue;
            };
            let rows = self.volumes.recovery(set);
            missing += damaged.missing.len();
            have += rows;
            if rows < damaged.missing.len() || damaged.missing.len() > MAX_MISSING {
                continue;
            }
            let files = damaged.paths.iter().map(|path| open(path));
            let files = files.collect::<Result<Vec<_>, _>>()?;
            rebuild(
                &self.volumes,
                set,
                &files,
                &damaged.missing,
                effort,
                &ctl.cancelled,
                &ctl.done,
            )?;
            for file in posted.iter_mut() {
                if damaged.paths.contains(&file.path) {
                    file.holes.clear();
                }
            }
        }
        self.damaged.clear();
        match posted.iter().find(|f| !f.holes.is_empty() && f.is_needed()) {
            None => Ok(()),
            Some(file) if missing == 0 => Err(UnpackError::new(
                Fault::Damaged,
                "Missing articles on every provider, and no PAR2 data covers them.",
            )
            .of(file.name())),
            Some(file) => Err(UnpackError::new(
                Fault::Damaged,
                format!(
                    "Too many articles are missing to repair: {missing} PAR2 blocks needed, \
                     {have} available."
                ),
            )
            .of(file.name())),
        }
    }
}

fn open(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).open(path)
}

/// A file of `posted` no article of which was found: the one called `name`, else any.
fn lost_file(posted: &[Posted], name: &str) -> Option<usize> {
    let lost = || (0..posted.len()).filter(|&i| posted[i].holes == [Posted::LOST]);
    lost()
        .find(|&i| posted[i].subject.eq_ignore_ascii_case(name))
        .or_else(|| lost().next())
}

/// Finds the file of `posted` each source of `set` is, by the hash of its first 16 KiB,
/// or by one of its slices when its start is missing or damaged; it gets its name from the set.
fn match_files(
    set: &RepairSet<'_>,
    posted: &mut [Posted],
    ctl: &Control,
) -> Result<Vec<Option<usize>>, UnpackError> {
    let sources = set.sources();
    let mut matched: Vec<Option<usize>> = vec![None; sources.len()];
    for (i, file) in posted.iter_mut().enumerate() {
        ctl.check()?;
        let on_disk = File::open(&file.path)?;
        let length = on_disk.metadata()?.len();
        let free = |at: &usize| matched[*at].is_none();
        let lost = |range: std::ops::Range<u64>| {
            file.holes
                .iter()
                .any(|hole| hole.start < range.end && range.start < hole.end)
        };
        let mut found = None;
        if !lost(0..16 << 10) {
            let mut head = Vec::new();
            (&on_disk).take(16 << 10).read_to_end(&mut head)?;
            let hash = moss_par2::hash_16k(&head);
            found = (0..sources.len()).filter(free).find(|&at| {
                // The size an article claims can be a little over the file's.
                let source = &sources[at].file;
                source.hash_16k == hash
                    && source.length <= length
                    && u128::from(source.length) * 100 >= u128::from(length) * 95
            });
        }
        if found.is_none() {
            let size = set.slice_size() as u64;
            // Past the longest file of the set there is nothing to compare with.
            let longest = (0..sources.len()).filter(free);
            let longest = longest.map(|at| sources[at].file.slices.len()).max();
            let there: Vec<u64> = (0..(length / size).min(longest.unwrap_or(0) as u64))
                .filter(|position| !lost(position * size..(position + 1) * size))
                .collect();
            // Spread over the file: damage comes in runs.
            for probe in 0..PROBES.min(there.len()) {
                let position = there[(2 * probe + 1) * there.len() / (2 * PROBES)];
                let slice = slice_checksum(&on_disk, size, position, &ctl.cancelled)?;
                found = (0..sources.len()).filter(free).find(|&at| {
                    let slices = &sources[at].file.slices;
                    usize::try_from(position).is_ok_and(|p| slices.get(p) == Some(&slice))
                });
                if found.is_some() {
                    break;
                }
            }
        }
        if let Some(at) = found {
            matched[at] = Some(i);
            file.par2 = Some(sources[at].file.name.clone());
        }
    }
    Ok(matched)
}
