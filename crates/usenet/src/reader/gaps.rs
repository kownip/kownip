// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/stream/src/gaps.rs and the
// damage caps of crates/core/src/media.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! Holes filled in one file, shared by every reader of it, and when to stop filling.

use std::collections::BTreeSet;
use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

/// Fills in a row that fail the read in a file without a damage budget.
const MAX_IN_A_ROW: usize = 2;
/// Fills further apart than this are not in a row, so ranges reopened by a player count
/// together while one seeking around does not.
const IN_A_ROW_WINDOW: Duration = Duration::from_secs(30);
/// Holes found by playback are forgotten after this long without a fill or good read.
const EXPIRY: Duration = Duration::from_secs(5 * 60);
/// One fill or alignment warning per file this often.
const LOG_EVERY: Duration = Duration::from_secs(60);
/// Damage caps for a file that stays playable; equality is allowed.
const MAX_RUN: usize = 4;
const MAX_DAMAGED: usize = 64;
/// Damaged bytes may be at most 1/50 = 2 % of the file.
const MAX_BYTES_DIVISOR: u64 = 50;

#[derive(Debug, Default)]
pub struct Gaps {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// Holes recorded in the file's metadata.
    known: BTreeSet<usize>,
    /// Holes playback found that the metadata did not record when opened.
    found: BTreeSet<usize>,
    /// Recorded holes playback filled, counted even when a repair may still fill them.
    filled: BTreeSet<usize>,
    /// Holes a committed repair filled for this read version; metadata still lists them.
    repaired: BTreeSet<usize>,
    /// Damage is capped as health caps a `degraded` file.
    budget: bool,
    in_a_row: Vec<Instant>,
    last_event: Option<Instant>,
    logged: Option<Instant>,
    suppressed: u64,
}

impl Gaps {
    /// Takes the file's recorded holes (flat segment indices) as of this open; `budget`
    /// when the file may play with damage up to health's caps.
    pub fn refresh(&self, mut known: BTreeSet<usize>, budget: bool) {
        let mut state = self.lock();
        state.expire();
        known.retain(|i| !state.repaired.contains(i));
        let State { found, filled, .. } = &mut *state;
        filled.extend(found.intersection(&known));
        filled.retain(|i| known.contains(i));
        found.retain(|i| !known.contains(i));
        state.known = known;
        state.budget = budget;
    }

    /// Nothing happened for so long that the state may be dropped.
    pub fn stale(&self) -> bool {
        self.lock()
            .last_event
            .is_none_or(|at| at.elapsed() >= EXPIRY)
    }

    /// A hole providers need not be asked about again.
    pub(crate) fn is_hole(&self, index: usize) -> bool {
        let state = self.lock();
        state.known.contains(&index) || state.found.contains(&index)
    }

    pub(crate) fn found(&self, index: usize) {
        let mut state = self.lock();
        state.expire();
        state.found.insert(index);
        state.last_event = Some(Instant::now());
    }

    pub(crate) fn repaired(&self, index: usize) {
        let mut state = self.lock();
        state.known.remove(&index);
        state.found.remove(&index);
        state.filled.remove(&index);
        state.repaired.insert(index);
    }

    /// The reader moved onto a good segment.
    pub(crate) fn good(&self) {
        let mut state = self.lock();
        state.in_a_row.clear();
        state.last_event = Some(Instant::now());
    }

    /// The reader moved onto the filled segment `index` of a file with segment `sizes`;
    /// fails once the file has more damage than playback should paper over. Recorded
    /// holes that `may_repair` are not counted until playback fills them.
    pub(crate) fn filled(
        &self,
        index: usize,
        sizes: impl FnOnce() -> Vec<u64>,
        may_repair: impl Fn(usize) -> bool,
    ) -> io::Result<()> {
        let mut state = self.lock();
        state.expire();
        let now = Instant::now();
        state.found.insert(index);
        state.last_event = Some(now);
        state
            .in_a_row
            .retain(|&at| now.duration_since(at) < IN_A_ROW_WINDOW);
        state.in_a_row.push(now);
        let limit = if state.budget { MAX_RUN } else { MAX_IN_A_ROW };
        let fills = state.in_a_row.len();
        if fills > limit {
            return Err(io::Error::other(format!(
                "{fills} unavailable segments in a row"
            )));
        }
        if state.budget {
            let (found, filled) = (&state.found, &state.filled);
            let damaged: Vec<usize> = state
                .known
                .iter()
                .filter(|&&i| found.contains(&i) || filled.contains(&i) || !may_repair(i))
                .chain(found)
                .copied()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            drop(state);
            if let Err(exceeded) = within_caps(&damaged, &sizes()) {
                let reason = match exceeded {
                    Exceeded::First => "the first segment is unavailable".to_owned(),
                    Exceeded::Run(run) => format!("{run} unavailable segments in a row"),
                    Exceeded::Count => format!("{} segments unavailable", damaged.len()),
                    Exceeded::Bytes => "more than 2 % of the file is unavailable".to_owned(),
                };
                return Err(io::Error::other(reason));
            }
        }
        Ok(())
    }

    /// Whether to warn about this file now, and how many warnings were held back before it.
    pub(crate) fn log(&self) -> Option<u64> {
        let mut state = self.lock();
        let now = Instant::now();
        if state
            .logged
            .is_some_and(|at| now.duration_since(at) < LOG_EVERY)
        {
            state.suppressed += 1;
            return None;
        }
        state.logged = Some(now);
        Some(std::mem::take(&mut state.suppressed))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn expire(&mut self) {
        if self.last_event.is_some_and(|at| at.elapsed() >= EXPIRY) {
            self.found.clear();
            self.filled.clear();
            self.in_a_row.clear();
            self.last_event = None;
        }
    }
}

/// Which damage cap a file breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exceeded {
    /// The first segment, which holds the container's header.
    First,
    Run(usize),
    Count,
    Bytes,
}

/// Whether damage at the sorted, distinct segment indices `damaged` stays playable in a
/// file whose segments have `sizes`.
fn within_caps(damaged: &[usize], sizes: &[u64]) -> Result<(), Exceeded> {
    if damaged.first() == Some(&0) {
        return Err(Exceeded::First);
    }
    let run = longest_run(damaged);
    if run > MAX_RUN {
        return Err(Exceeded::Run(run));
    }
    if damaged.len() > MAX_DAMAGED {
        return Err(Exceeded::Count);
    }
    let lost: u64 = damaged.iter().filter_map(|&i| sizes.get(i)).sum();
    if lost * MAX_BYTES_DIVISOR > sizes.iter().sum() {
        return Err(Exceeded::Bytes);
    }
    Ok(())
}

fn longest_run(sorted: &[usize]) -> usize {
    let (mut best, mut run) = (0, 0);
    for (k, &i) in sorted.iter().enumerate() {
        run = if k > 0 && sorted[k - 1] + 1 == i {
            run + 1
        } else {
            1
        };
        best = best.max(run);
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZES: fn() -> Vec<u64> = || vec![10; 10_000];

    #[tokio::test(start_paused = true)]
    async fn fails_fills_in_a_row_until_a_good_read_or_expiry() {
        let gaps = Gaps::default();
        gaps.refresh(BTreeSet::new(), false);
        assert!(gaps.filled(5, SIZES, |_| false).is_ok());
        assert!(gaps.filled(9, SIZES, |_| false).is_ok());
        gaps.good();
        assert!(gaps.filled(20, SIZES, |_| false).is_ok());
        assert!(gaps.filled(21, SIZES, |_| false).is_ok());
        assert!(gaps.filled(22, SIZES, |_| false).is_err(), "third in a row");
        assert!(gaps.is_hole(22));

        tokio::time::advance(IN_A_ROW_WINDOW).await;
        assert!(
            gaps.filled(23, SIZES, |_| false).is_ok(),
            "older fills left the run"
        );
        tokio::time::advance(EXPIRY).await;
        assert!(gaps.stale());
        gaps.refresh(BTreeSet::new(), false);
        assert!(!gaps.is_hole(22), "found holes expire");
    }

    #[tokio::test(start_paused = true)]
    async fn caps_damage_like_health_when_budgeted() {
        let gaps = Gaps::default();
        gaps.refresh((1..=63).map(|i| i * 10).collect(), true);
        assert!(
            gaps.filled(700, SIZES, |_| false).is_ok(),
            "64 holes are within the cap"
        );
        gaps.good();
        assert!(gaps.filled(710, SIZES, |_| false).is_err(), "65 are not");

        gaps.refresh(BTreeSet::new(), true);
        assert!(
            gaps.filled(0, SIZES, |_| false).is_err(),
            "the first segment"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn repairable_holes_count_only_once_playback_fills_them() {
        // 100 equal segments: three holes are 3 %, over the 2 % byte cap.
        let sizes = || vec![10; 100];
        let gaps = Gaps::default();
        gaps.refresh([5, 50, 70].into(), true);
        let repairable = |i| i == 50 || i == 70;
        assert!(gaps.filled(5, sizes, repairable).is_ok());
        gaps.good();
        assert!(gaps.filled(50, sizes, repairable).is_ok());
        gaps.good();
        assert!(
            gaps.filled(70, sizes, repairable).is_err(),
            "repairs that are not there count once filled"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_found_hole_metadata_records_and_then_clears_is_asked_about_again() {
        let gaps = Gaps::default();
        gaps.refresh(BTreeSet::new(), false);
        assert!(gaps.filled(5, SIZES, |_| false).is_ok());
        gaps.refresh([5].into(), false);
        assert!(gaps.is_hole(5));
        gaps.refresh(BTreeSet::new(), false);
        assert!(
            !gaps.is_hole(5),
            "providers are asked once health clears it"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_filled_repairable_hole_stays_counted_once_metadata_records_it() {
        let sizes = || vec![10; 100];
        let gaps = Gaps::default();
        gaps.refresh(BTreeSet::new(), true);
        assert!(gaps.filled(50, sizes, |_| true).is_ok());
        gaps.good();
        gaps.refresh([50, 70].into(), true);
        assert!(gaps.filled(5, sizes, |_| true).is_ok());
        gaps.good();
        assert!(
            gaps.filled(70, sizes, |_| true).is_err(),
            "the hole filled before the refresh still counts"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_same_version_refresh_keeps_repaired_holes_out() {
        let sizes = || vec![10; 100];
        let gaps = Gaps::default();
        gaps.refresh([0, 50].into(), true);
        gaps.repaired(0);
        // A second open of the same revision still reads both holes from metadata.
        gaps.refresh([0, 50].into(), true);
        assert!(!gaps.is_hole(0));
        assert!(gaps.filled(50, sizes, |_| false).is_ok());
    }
}
