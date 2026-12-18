---
name: verify-playback-history
description: "Formally verify kownip's playback history and admin Insights: the history recorder racing the session registry (opens, media requests, drop, expiry, sweep, failed and retried writes, a crash and close_left_open) with TLA+ and /statechart, and the pure rules (watch time, close, step, viewings, plays, day/week/month buckets in any time zone, the range read and its SQL, the range parameters, the daily record merge and its SQL upsert) with proptest on the real code. Use before finishing any change to crates/playback/src/history/, crates/playback/src/sessions.rs, crates/admin/src/insights/ or crates/admin/src/metricshistory/daily.rs."
---

# Verify the playback history and Insights

moss writes one `playback_history` row per playback session and the admin Insights page counts plays from those rows. A wrong row is a wrong number on the Insights page forever: it is never recomputed. This skill checks two things:

- **The recorder**, as a bounded TLA+ model checked by TLC (`docs/tla/PlaybackHistoryRecorder.tla`). The recorder races the session registry, `Recorder::opened`, failed database writes and crashes. Tests reach few of those orders, and the model checks all of them within its bounds.
- **The pure rules**, as `proptest` property tests that call the real functions with generated inputs: `history::logic`, `insights::{buckets, compute, http::parse_range}`, the SQL of `history::Store::range`, and `metricshistory::daily` with its SQL upsert.

**Sync commit:** `bf5d9668`.

## When this skill applies

Run `git diff --name-only bf5d9668..HEAD` and `git status --short`. If a file in the coverage record changed, follow this skill before you call the change done.

## Coverage record

| Check | Covered files and symbols | What it verifies |
| --- | --- | --- |
| TLA+ [PlaybackHistoryRecorder.tla](../../../docs/tla/PlaybackHistoryRecorder.tla) with [.cfg](../../../docs/tla/PlaybackHistoryRecorder.cfg) and [Two.cfg](../../../docs/tla/PlaybackHistoryRecorderTwo.cfg) | `crates/playback/src/history/recorder.rs`: `Recorder::{opened, tick, close_left_open, start}`, `later_start`, `replaced_by`, `Tracked` (`left_open`, `dirty`, `version`)<br>`crates/playback/src/history/logic.rs`: `start_position`, `watch_ms`, `end_reading`, `measure`, `close`, `end_reason`, `refresh`, `step`, `advance`<br>`crates/playback/src/history/store.rs`: `Store::{save, open_rows}`<br>`crates/playback/src/sessions.rs`: `Registry::{start, touch, add_bytes, stop, follow, states}`, `sweep`, `expired`, `dropped`, `over`, `GRACE_MS`<br>`src/server/playback.rs`: `StartSessions::open`<br>`src/server/video.rs`: `VideoMount::handle` (clock read, `touch`, the byte sink)<br>`src/app/mod.rs`: `close_left_open`, then `start` | The order of a pass's steps against session opens, requests, drops, expiry, the sweep, progress saves, failed writes and a crash. The stored row never goes back. A closed row has valid bounds. A clean entry equals the stored row. The recorder forgets only final rows. Every tracked session is let go in the end. A failed write is written later. A closed row has an end reason and an open row has none. The final row holds what the registry counted (F1, F2) and the last saved position (F3). Every stored open row is closed in the end (F4, F5). |
| proptest `crates/playback/src/history/logic/tests/props.rs` (`prop_*`) | `crates/playback/src/history/logic.rs`: every function | The documented invariants of each rule. A row driven through 1–24 passes the way `tick` drives it. `viewings` splits the sessions into groups, and its first session, sums and play method follow the `InsightsRange` definitions. |
| Recorder replays `crates/playback/src/history/recorder/tests/findings.rs` | `recorder.rs`, `sessions.rs` (real database and registry) | F1, F3 and F5 below replayed on the real code. They pass now, and each failed before its fix. |
| proptest `crates/admin/src/insights/tests/props.rs` (`prop_*`) | `crates/admin/src/insights/buckets.rs`: `bucket_for`, `day_start`, `bucket_date`, `starts`, `index`, `hour_of_week`<br>`crates/admin/src/insights/compute.rs`: `plays`, `playback_series`, `hours`, `stats`, `ranked`, `unfinished`, `median`<br>`crates/admin/src/insights/http.rs`: `parse_range`<br>`crates/playback/src/history/store.rs`: `Store::range` (SQL on SQLite) | Bucket starts in every `chrono_tz` zone, 1970–2100, DST, skipped dates and large offset changes included. Starts are strictly increasing, each bucket ends where the next day, week or month begins on the zone's clock, the last one holds the rest of the range, and each instant is in one bucket. `PROPTEST_CASES` sets the case count of every test in the file. Plays per bucket and per hour add up. Stats and rankings are exact. The range parameter rules hold. The range SQL selects its rule, including the last session before `from` (F6). |
| proptest `crates/admin/src/metricshistory/daily/tests/props.rs` (`prop_*`) | `crates/admin/src/metricshistory/daily.rs`: `utc_day`, `sample_bytes`, `from_sample`, `merge`, `fold`, `Daily::{record, flush, add}`, `read_days` | `merge` is commutative and associative. Folding in pieces equals one fold. Flushing through the real SQL upsert in chunks, with a new `Daily` per chunk as across restarts, stores the same days as one fold, including the `peak_at` tie rule. |

## How to run the check

From the repository root you need Java 11 or later, `tla2tools.jar` at `~/.local/lib/tla/tla2tools.jar` (or set `TLA2TOOLS` and `JAVA`), and cargo:

```sh
bash .agents/skills/verify-playback-history/scripts/check.sh              # all: ~10 min TLC + the cargo tests
bash .agents/skills/verify-playback-history/scripts/check.sh --tla-only   # the model only
bash .agents/skills/verify-playback-history/scripts/check.sh --rust-only  # the property tests and replays only
```

Exit 0 means all of the following:

- The two code configs pass.
- Every broken variant fails with the property named for it.
- The `history::`, `insights::` and `metricshistory::daily` tests pass.

A line marked `FAIL` says what changed.

**Read every TLA+ result with the pstack `/statechart` skill.** Give it `docs/tla/PlaybackHistoryRecorder.tla` with one of the configs, from a scratch folder outside the repo. On a violation it gives the shortest path in plain words. The model has more than 500 states, so it draws only bug paths. `check.sh` also prints the action names of a failing trace. `/statechart` caps its reruns at 100,000 states, so it can report a liveness property as unchecked; `check.sh` checks every property in full.

## The model

**Model to code.** Each action of the model is one step that the code takes without an `await` or a lock release in it:

- `OpenRegister`: `Registry::start`.
- `OpenRead`: the progress read in `opened`.
- `OpenSave`: `Store::save` plus the insert (a failure leaves `dirty`).
- `RequestBegin`: `handle` reads the clock and the signer accepts the link.
- `RequestTouch`: `touch` with the request's time.
- `RequestBody`: `add_bytes`, which does not look at the expiry, but takes nothing after the final read.
- `SaveProgress`: the player's `watch_progress` upsert.
- `Stop`: `Registry::stop` (the link expires now).
- `Sweep`: `sweep`, which any `start`, `snapshot` or `counts` call runs. A followed registry keeps a session until `states` read it as `Over`.
- `TickSnapshot`: `registry.states(now)`: it sweeps first, then marks the `Over` sessions read.
- `TickDecide`: the first `tracked` lock, which runs `step`, `advance`, `later_start`, `end_reason` and the forgets.
- `TickRead`: one end reading.
- `TickApply`: the second lock, which looks the later session up again, runs `close`, `measure` or `refresh` and builds the write list with versions.
- `TickWrite`: one `save`, which clears `dirty` only when the version did not move.
- `Crash`, `StartupList`: `close_left_open` lists the open rows, tracks them as `left_open` and runs a first pass (the normal `Tick*` steps) before any session opens. A failed write is retried by the passes after it.

**Properties of the code.** All of them hold:

- `StoredNeverGoesBack`: a stored row never loses data, so `last_seen_at` and `bytes` never decrease. *Harm:* watch time or bytes already shown on Insights would shrink.
- `ClosedRowBounds`: a closed row has `ended_at = last_seen_at ≥ started_at` and `0 ≤ watch_ms ≤ ended_at − started_at`. *Harm:* negative or impossible watch time.
- `CleanMeansStored`: an entry that is not `dirty` equals the stored row. *Harm:* a change that is never written.
- `ForgottenRowIsFinal`: a forgotten session's row is closed, and it is the row the recorder last held. *Harm:* a row left open or stale forever.
- `ForgetsOnlyFinalRows`: the recorder forgets only a closed, clean row whose session the registry no longer holds, so a pass read it as `Over` first.
- `ClosedRowHasReason`: a stored row has an end reason exactly when it is closed, and `crashed` only after a crash.
- `FinalRowHasWhatTheRegistryCounted` (F1, F2): the final row holds every request time and byte the registry counted (since the last crash).
- `FinalRowHasTheLastSave` (F3): the final row ends at least at the last position saved before the link expired, when no later session ends it.
- `EveryStoredRowCloses` (F4, F5): every stored open row is closed in the end.
- `TrackedRowsLetGo`: every followed session is let go in the end, closed and final (or a crash takes it). This also covers "a reopened row is closed again".
- `FailedWriteWrittenLater`: a failed write is written by a later pass.

**Bounds.**

- `PlaybackHistoryRecorder.cfg`: 1 session, clock 0..3 (one step is about one 30 s pass), link lifetime 2, grace 1, drop gap 1, 1 request, 2 saved positions, 1 failed write, 1 crash, liveness checked. 2,451,184 states, ~4.5 min.
- `PlaybackHistoryRecorderTwo.cfg`: 2 sessions of one user and title. The second only opens: it races the passes and its start reading ends the first through `later_start`. No crash, safety properties only. 7,080,243 states, ~1.3 min.
- A request in flight ends within the grace of its link's expiry (the model's clock waits for it). A body that streams longer is not counted by the code either.
- The time steps are coarse, so the model treats a request that reads the clock and then touches as possibly far apart. In the code they are microseconds apart.

**Not modeled:**

- A failed `open_rows` listing: `close_left_open` returns the error and the rows stay open until the next start.
- Client names: a later session of the title always counts as `replaced` (the code also compares `client_name`; `prop_end_reason_follows_its_priority` covers the order of reasons).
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
| `forget_early` | `step`: forget a closed row the registry still holds | `ForgetsOnlyFinalRows` |
| `no_close_newer` | `step`: drop the `(false, _) if newer => Close` arm | `FinalRowHasWhatTheRegistryCounted` |
| `sweep_unfollowed` | `sweep`: remove an expired session without waiting for the final read | `FinalRowHasWhatTheRegistryCounted` |
| `no_refresh` | `step`: no `Refresh` arm, so a closed row is never read again | `FinalRowHasTheLastSave` |
| `startup_untracked` | `close_left_open`: do not track the open rows | `EveryStoredRowCloses` |
| `close_no_reason` | `close`: no `end_reason` | `ClosedRowHasReason` |
| `reopen_keeps_reason` | `advance`: a reopened row keeps its `end_reason` | `ClosedRowHasReason` |
| `clean_on_failed_write` | `tick`: clear `dirty` when `save` fails | `CleanMeansStored` |
| `measure_no_max` | `measure`: `last_seen_at = end.updated_at` without `max` | `StoredNeverGoesBack` |
| `watch_no_cap` | `watch_ms`: no `.min(wall)` | `ClosedRowBounds` |
| `write_changed_only` | `tick`: write only the rows this pass changed, not every dirty one | `FailedWriteWrittenLater` |

## Fixed findings

These six were open until the recording work. Each has a model property (or a proptest) and a replay on the real code.

- **F1. The sweep took an expired session before the pass read its last requests.** Fixed by `GRACE_MS` and `final_read` in `sessions.rs`: with a followed registry, `sweep` keeps an expired session until `states` read it as `Over`, after 5 min. Model: `FinalRowHasWhatTheRegistryCounted`. Replay: `finding_bytes_before_expiry_are_lost_when_the_sweep_comes_first`.
- **F2. A request in flight across the forgetting pass was lost.** Fixed by the same grace: `add_bytes` stops at the final read, and a row is forgotten only after that read. A body that streams more than the grace after the expiry is still not counted (the model's clock does not pass the grace while a request is in flight).
- **F3. A position saved after the row closed was never stored.** Fixed by `Step::Refresh` and `logic::refresh`: a closed row whose session is dropped, expired or over is read again, and it closes again when the reading is not older than its last save. Model: `FinalRowHasTheLastSave`. Replay: `finding_a_save_after_the_close_is_lost`.
- **F4. A failed write in `close_left_open` left rows open.** Fixed: the rows join the tracked map as `left_open` and a first pass closes them; a failed write is retried by the next passes. Model: `EveryStoredRowCloses`. Replay: `a_failed_write_of_a_left_open_row_is_retried`.
- **F5. `close_left_open` ended an earlier row with a later session's position.** Fixed by the same first pass, which uses `later_start` (the later session's start reading, kept in the row as `start_reading`). Replay: `finding_close_left_open_takes_a_later_sessions_position`.
- **F6. The range read could drop the session before the range.** Fixed in `Store::range`: for each user and title with a session in the range, it also loads the last session that started before `from`. proptest `prop_range_read_groups_like_the_whole_history` and `prop_range_read_keeps_the_previous_session`.

**Fixed while verifying:** `buckets::starts` stopped at a date with no instant (Pacific/Apia 2011-12-30, Pacific/Fakaofo 2011-12-30, Pacific/Kwajalein 1993-08-21). `day_start` of that date equals the next date's start, so the loop hit `next <= start` and broke. A day range over that date then had its last bucket run to `to`. `starts` now moves on to the next later start. Regression: `prop_starts_cover_a_skipped_date`, and `prop_starts_cover_the_range_in_any_zone` now includes skipped dates.

**Fixed while verifying (2026-12-18):** `day_start` looked for the first whole minute of a date, so a date whose first instant is not a whole minute started late. Africa/Monrovia went from -00:44:30 to GMT as 1972-01-07 began: that date starts at 00:44:30, and `day_start` gave 00:45:00, putting 30 seconds in the day before. It now finds the first second that exists. Regression: `prop_day_start_on_a_change_of_seconds`. In the same pass, `prop_starts_cover_the_range_in_any_zone` failed on Antarctica/Vostok, which went back 7 hours (+07 to -00) as January 1994 ended: that month's bucket is correctly 751 hours long, and the property's length bound (calendar length plus 4 hours) was wrong. The property now checks that each bucket ends where the next day, week or month begins on the zone's clock. Regression: `prop_starts_cover_a_seven_hour_change_back`.

## Workflow when code changes

1. **Compare the diff with the coverage record.** Use `git diff bf5d9668..HEAD` on the covered files.
2. **Keep the model one-to-one with the code.** When `tick`, `opened`, `close_left_open`, `step`, `advance`, `measure` or the registry changes, change the matching action first. Keep each action to one step that the code takes without an `await` or a lock release. Never weaken a property or shrink a bound to make a check pass.
3. **Keep the property tests calling the real functions.** A new rule in `logic.rs`, `buckets.rs`, `compute.rs`, `http.rs` or `daily.rs` gets a `prop_` test that states its promise. Generators must reach its edges: exact thresholds, ties, DST days, skipped dates.
4. **Run `check.sh` and read each TLA+ result with `/statechart`.** Decide what a failure is:
   - **A real bug.** Every step of the trace is something the code can do. Replay it on the real code first, as in `recorder/tests/findings.rs`, then fix the code.
   - **A modeling error.** An action does something the code cannot do, or the model joins two steps that the code splits. Fix the model and say why in its comment.
5. **Show that a new or changed property can fail.** Make a scratch change to the real code it guards, and add a matching `Break` variant for the model. See the check fail, revert the scratch change, and add the variant to the table above and to `check.sh`.
6. **Move the sync commit.** Do it only after you commit, confirm that the model and the tests describe the code at the new commit, and see `check.sh` exit 0.
