---
name: verify-playback-history
description: "Formally verify kownip's playback history and admin Insights: the history recorder racing the session registry (opens, media requests, drop, expiry, sweep, failed and retried writes, a crash and close_left_open) with TLA+ and /statechart, and the pure rules (watch time, close, step, viewings, plays, day/week/month buckets in any time zone, the range read and its SQL, the range parameters, the daily record merge and its SQL upsert) with proptest on the real code. Use before finishing any change to crates/playback/src/history/, crates/playback/src/sessions.rs, crates/admin/src/insights/ or crates/admin/src/metricshistory/daily.rs."
---

# Verify the playback history and Insights

moss writes one `playback_history` row per playback session and the admin Insights page counts plays from those rows. A wrong row is a wrong number on the Insights page forever: it is never recomputed. This skill checks two things:

- **The recorder**, as a bounded TLA+ model checked by TLC (`docs/tla/PlaybackHistoryRecorder.tla`). The recorder races the session registry, `Recorder::opened`, failed database writes and crashes. Tests reach few of those orders, and the model checks all of them within its bounds.
- **The pure rules**, as `proptest` property tests that call the real functions with generated inputs: `history::logic`, `insights::{buckets, compute, http::parse_range}`, the SQL of `history::Store::range`, and `metricshistory::daily` with its SQL upsert.

**Sync commit:** `e3874da5`. At this commit the covered code was **not committed yet**: it was uncommitted work on branch `kow/admin-insights`. Run `git log --diff-filter=A --format=%h -- crates/playback/src/history/recorder.rs | tail -n 1` to find the first commit that contains it. Run this skill against that commit and compare the coverage record with its diff. Then move the sync commit to it.

## When this skill applies

Run `git diff --name-only e3874da5..HEAD` and `git status --short`. If a file in the coverage record changed, follow this skill before you call the change done.

## Coverage record

| Check | Covered files and symbols | What it verifies |
| --- | --- | --- |
| TLA+ [PlaybackHistoryRecorder.tla](../../../docs/tla/PlaybackHistoryRecorder.tla) with [.cfg](../../../docs/tla/PlaybackHistoryRecorder.cfg), [Two.cfg](../../../docs/tla/PlaybackHistoryRecorderTwo.cfg) and [Findings.cfg](../../../docs/tla/PlaybackHistoryRecorderFindings.cfg) | `crates/playback/src/history/recorder.rs`: `Recorder::{opened, tick, close_left_open, start}`, `later_start`, `Tracked` (`dirty`, `version`)<br>`crates/playback/src/history/logic.rs`: `start_position`, `watch_ms`, `end_reading`, `measure`, `close`, `step`, `advance`<br>`crates/playback/src/history/store.rs`: `Store::{save, open_rows}`<br>`crates/playback/src/sessions.rs`: `Registry::{start, touch, add_bytes, states}`, `sweep`, `expired`, `dropped`<br>`src/server/playback.rs`: `StartSessions::open`<br>`src/server/video.rs`: `VideoMount::handle` (clock read, `touch`, the byte sink)<br>`src/app/mod.rs`: `close_left_open`, then `start` | The order of a pass's steps against session opens, requests, drops, expiry, the sweep, progress saves, failed writes and a crash. The stored row never goes back. A closed row has valid bounds. A clean entry equals the stored row. The recorder forgets only final rows. Every tracked session is let go in the end. A failed write is written later. |
| proptest `crates/playback/src/history/logic/tests/props.rs` (`prop_*`) | `crates/playback/src/history/logic.rs`: every function | The documented invariants of each rule. A row driven through 1–24 passes the way `tick` drives it. `viewings` splits the sessions into groups, and its first session, sums and play method follow the `InsightsRange` definitions. |
| Recorder replays `crates/playback/src/history/recorder/tests/findings.rs` (ignored) | `recorder.rs`, `sessions.rs` (real database and registry) | F1, F3 and F5 below replayed on the real code. Each test must fail until its finding is fixed. |
| proptest `crates/admin/src/insights/tests/props.rs` (`prop_*`) | `crates/admin/src/insights/buckets.rs`: `bucket_for`, `day_start`, `bucket_date`, `starts`, `index`, `hour_of_week`<br>`crates/admin/src/insights/compute.rs`: `plays`, `playback_series`, `hours`, `stats`, `ranked`, `unfinished`, `median`<br>`crates/admin/src/insights/http.rs`: `parse_range`<br>`crates/playback/src/history/store.rs`: `Store::range` (SQL on SQLite) | Bucket starts in every `chrono_tz` zone, 1970–2100, DST and skipped dates included. Starts are strictly increasing, cover the range, and put each instant in one bucket. Plays per bucket and per hour add up. Stats and rankings are exact. The range parameter rules hold. The range SQL selects its rule. F6 is checked as two ignored tests. |
| proptest `crates/admin/src/metricshistory/daily/tests/props.rs` (`prop_*`) | `crates/admin/src/metricshistory/daily.rs`: `utc_day`, `sample_bytes`, `from_sample`, `merge`, `fold`, `Daily::{record, flush, add}`, `read_days` | `merge` is commutative and associative. Folding in pieces equals one fold. Flushing through the real SQL upsert in chunks, with a new `Daily` per chunk as across restarts, stores the same days as one fold, including the `peak_at` tie rule. |

## How to run the check

From the repository root you need Java 11 or later, `tla2tools.jar` at `~/.local/lib/tla/tla2tools.jar` (or set `TLA2TOOLS` and `JAVA`), and cargo:

```sh
bash .agents/skills/verify-playback-history/scripts/check.sh              # all: ~1.5 min TLC + the cargo tests
bash .agents/skills/verify-playback-history/scripts/check.sh --tla-only   # the model only
bash .agents/skills/verify-playback-history/scripts/check.sh --rust-only  # the property tests and replays only
```

Exit 0 means all of the following:

- The two code configs pass.
- Every broken variant fails with the property named for it.
- Every open finding still fails as recorded below.
- The `history::`, `insights::` and `metricshistory::daily` tests pass.

A line marked `FAIL` says what changed.

**Read every TLA+ result with the pstack `/statechart` skill.** Give it `docs/tla/PlaybackHistoryRecorder.tla` with one of the configs, from a scratch folder outside the repo. On a violation it gives the shortest path in plain words. The model has more than 500 states, so it draws only bug paths. `check.sh` also prints the action names of a failing trace. `/statechart` caps its reruns at 100,000 states and reports `EveryStoredRowCloses` as unchecked on `Findings.cfg`. `check.sh` checks that property on its own.

## The model

**Model to code.** Each action of the model is one step that the code takes without an `await` or a lock release in it:

- `OpenRegister`: `Registry::start`.
- `OpenRead`: the progress read in `opened`.
- `OpenSave`: `Store::save` plus the insert (a failure leaves `dirty`).
- `RequestBegin`: `handle` reads the clock and the signer accepts the link.
- `RequestTouch`: `touch` with the request's time.
- `RequestBody`: `add_bytes`, which does not look at the expiry. With `Split = FALSE`, the three request steps are one step, `RequestWhole`.
- `SaveProgress`: the player's `watch_progress` upsert.
- `Sweep`: `sweep`, which any `start`, `snapshot` or `counts` call runs.
- `TickSnapshot`: `registry.states(now)`.
- `TickDecide`: the first `tracked` lock, which runs `step`, `advance`, forget and `later_start`.
- `TickRead`: one end reading.
- `TickApply`: the second lock, which runs `close` or `measure` and builds the write list with versions.
- `TickWrite`: one `save`, which clears `dirty` only when the version did not move.
- `Crash`, `StartupList`, `StartupClose`, `StartupDone`: `close_left_open`, which stops at the first failed write (`?`).

**Properties of the code.** All of them hold:

- `StoredNeverGoesBack`: a stored row never loses data, so `last_seen_at` and `bytes` never decrease. *Harm:* watch time or bytes already shown on Insights would shrink.
- `ClosedRowBounds`: a closed row has `ended_at = last_seen_at ≥ started_at` and `0 ≤ watch_ms ≤ ended_at − started_at`. *Harm:* negative or impossible watch time.
- `CleanMeansStored`: an entry that is not `dirty` equals the stored row. *Harm:* a change that is never written.
- `ForgottenRowIsFinal`: a forgotten session's row is closed, and it is the row the recorder last held. *Harm:* a row left open or stale forever.
- `ForgetsOnlyFinalRows`: the recorder forgets only a closed, clean row whose link expired, after a pass that saw nothing newer.
- `TrackedRowsLetGo`: every followed session is let go in the end, closed and final (or a crash takes it). This also covers "a reopened row is closed again".
- `FailedWriteWrittenLater`: a failed write is written by a later pass.

**Bounds.**

- `PlaybackHistoryRecorder.cfg`: 1 session, clock 0..3 (one step is about one 30 s pass), link lifetime 2, drop gap 1, 1 request, 2 saved positions, 1 failed write, 1 crash, liveness checked. 372,011 states, ~35 s.
- `PlaybackHistoryRecorderTwo.cfg`: 2 sessions of one user and title. The second only opens: it races the passes and its start reading ends the first through `later_start`. No crash, safety properties only. 3,398,069 states, ~25 s.
- The time steps are coarse, so the model treats a request that reads the clock and then touches as possibly far apart. In the code they are microseconds apart.

**Not modeled:**

- `completed`, durations and `watched` (the logic property tests check them).
- Two requests of one session in flight at once.
- Link lifetimes that differ per session (`playback_ttl` can change at run time).
- A clock that goes back.
- The final pass on a clean shutdown, which is a crash right after a pass.
- Two moss processes on one database.

**Broken variants.** `check.sh` runs each one. Each sets `Break` and must fail the property named:

| `Break` | The code change it stands for | Fails |
| --- | --- | --- |
| `forget_dirty` | `tick`: forget on `Step::Forget` without `if !entry.dirty` | `ForgottenRowIsFinal` |
| `forget_open` | `step`: an open row whose link expired gets `Forget`, not `Close` | `ForgottenRowIsFinal` |
| `no_close_newer` | `step`: drop the `(false, _) if newer => Close` arm | `ForgetsOnlyFinalRows` |
| `clean_on_failed_write` | `tick`: clear `dirty` when `save` fails | `CleanMeansStored` |
| `measure_no_max` | `measure`: `last_seen_at = end.updated_at` without `max` | `StoredNeverGoesBack` |
| `watch_no_cap` | `watch_ms`: no `.min(wall)` | `ClosedRowBounds` |
| `write_changed_only` | `tick`: write only the rows this pass changed, not every dirty one | `FailedWriteWrittenLater` |

## Open findings

Each finding still fails in `check.sh`. The model's finding properties are in `PlaybackHistoryRecorderFindings.cfg`. When a fix lands, its check stops failing. `check.sh` then says so. Move the property into `PlaybackHistoryRecorder.cfg`, or drop the `#[ignore]`, and update this list.

- **F1. The sweep takes an expired session before the pass reads its last requests.** TLA+ `FinalRowHasWhatTheRegistryCounted` (`Split = FALSE`). Replay: `finding_bytes_before_expiry_are_lost_when_the_sweep_comes_first`.
  1. A pass stores the row at 50 min with 100 bytes.
  2. A request at 59 min adds 50 bytes.
  3. The link expires at 60 min.
  4. A `snapshot` (the streams view) or another start sweeps the session.
  5. The next pass gets no state for it, closes the row from the 50-min values, and forgets it.

  The final row has 100 bytes, and the registry had counted 150. It loses up to one pass of requests and bytes, for sessions that were still active when their link expired.
- **F2. A request in flight across the forgetting pass is lost.** TLA+ `FinalRowHasWhatTheRegistryCounted` (`Sweeps = FALSE`).
  1. A request is accepted before the expiry.
  2. A pass with nothing new forgets the closed row.
  3. The request's `touch` or its body's `add_bytes` lands after that pass. `add_bytes` does not look at the expiry.

  The registry counts more than the final row. Likely only for a response body that is still streaming 30 s after the expiry.
- **F3. A position saved after the row closed is never stored.** TLA+ `FinalRowHasTheLastSave`. Replay: `finding_a_save_after_the_close_is_lost`.
  1. The player fetches ahead and saves 1:00.
  2. The session drops at 6 min.
  3. The pass closes the row with end 1:00.
  4. The player plays from its buffer and saves 20:00 with no media request.
  5. The link expires, and the pass forgets the row.

  The final row has end 1:00 and watch 1:00, where the saves say 20:00 and 20:00. `step` reads progress only on Update or Close. A closed row whose session is dropped or expired, with no new request, is kept or forgotten without a read. Completions are missed when a player plays more than the drop gap (5 min) from its buffer.
- **F4. A failed write in `close_left_open` leaves rows open.** TLA+ `EveryStoredRowCloses`.
  1. A crash leaves an open row.
  2. At start, `close_left_open` fails on its first write and returns (`?`).
  3. `src/app/mod.rs` logs the error and starts.

  No one follows the row, so it stays open until a later start succeeds. The rows after the failed one are not tried either.
- **F5. `close_left_open` ends an earlier row with a later session's position.** Replay: `finding_close_left_open_takes_a_later_sessions_position`.
  1. Session A opens.
  2. At 10 min A saves 10:00, and a quality switch opens B.
  3. B plays to the end and marks the title watched.
  4. The process dies before a pass closed A.
  5. At start, A is closed with the current saved position.

  Row A ends at 99:00 and is completed. A pass would have ended it at 10:00 through `later_start`. A is then completed, so `starts_new_viewing` makes B a second viewing, and one watch counts as two plays.
- **F6. The range read can drop the session before the range.** proptest `prop_range_read_groups_like_the_whole_history` and `prop_range_read_keeps_the_previous_session` (ignored). The setup is one user and one movie, with times in hours:
  - s00 starts at +2.5 and is last seen at +30.5.
  - s02 starts at +2.5, sorts after s00, and is last seen at +2.5.
  - s01 starts at +38 and completed.
  - The range runs from +27 to +38.5.

  Over the whole history, s01 follows s02 by 35.5 h, so it starts a new viewing and the range has 1 play. `Store::range` skips s02, because its last request is before `from − 24 h`. So s01 joins s00's viewing, which starts before `from`, and the range has 0 plays. This breaks the doc of `Store::range`, "grouped as if the whole history had been read". It needs an earlier session of a title that is seen later than a shorter one inside it, then a replay about a day later.

**Fixed while verifying:** `buckets::starts` stopped at a date with no instant (Pacific/Apia 2011-12-30, Pacific/Fakaofo 2011-12-30, Pacific/Kwajalein 1993-08-21). `day_start` of that date equals the next date's start, so the loop hit `next <= start` and broke. A day range over that date then had its last bucket run to `to`. `starts` now moves on to the next later start. Regression: `prop_starts_cover_a_skipped_date`, and `prop_starts_cover_the_range_in_any_zone` now includes skipped dates.

## Workflow when code changes

1. **Compare the diff with the coverage record.** Use `git diff e3874da5..HEAD` on the covered files.
2. **Keep the model one-to-one with the code.** When `tick`, `opened`, `close_left_open`, `step`, `advance`, `measure` or the registry changes, change the matching action first. Keep each action to one step that the code takes without an `await` or a lock release. Never weaken a property or shrink a bound to make a check pass.
3. **Keep the property tests calling the real functions.** A new rule in `logic.rs`, `buckets.rs`, `compute.rs`, `http.rs` or `daily.rs` gets a `prop_` test that states its promise. Generators must reach its edges: exact thresholds, ties, DST days, skipped dates.
4. **Run `check.sh` and read each TLA+ result with `/statechart`.** Decide what a failure is:
   - **A real bug.** Every step of the trace is something the code can do. Replay it on the real code first, as in `recorder/tests/findings.rs`, then fix the code.
   - **A modeling error.** An action does something the code cannot do, or the model joins two steps that the code splits. Fix the model and say why in its comment.
5. **Show that a new or changed property can fail.** Make a scratch change to the real code it guards, and add a matching `Break` variant for the model. See the check fail, revert the scratch change, and add the variant to the table above and to `check.sh`.
6. **Move the sync commit.** Do it only after you commit, confirm that the model and the tests describe the code at the new commit, and see `check.sh` exit 0.
