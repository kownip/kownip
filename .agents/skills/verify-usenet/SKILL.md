---
name: verify-usenet
description: "Formally verify kownip's Usenet engine (NNTP connection pool, priority admission, health reserve, Client::replace account sharing, segment cache) and built-in Usenet downloader (job persistence, cancellation/removal, multi-engine resume, UsenetRuntime provider sync) using TLA+ and /statechart. Also the health-on-import first check (usenet-health.check task vs the timed usenet-health job). Use before finishing any change to crates/usenet/src/nntp/, crates/usenet/src/reader/cache.rs, crates/download/src/engine_usenet/, or the check paths in crates/acquisition/src/usenet_health.rs."
---

# Verify Usenet Engine and Downloader Logic

This skill formally verifies the high-consequence concurrency and state-machine invariants of `moss-usenet` (`crates/usenet/`) and the built-in Usenet downloader (`crates/download/src/engine_usenet/`) using bounded TLA+ models checked by TLC.

**Sync commit:** `d096c53e`

## When this skill applies

Run `git diff --name-only d096c53e..HEAD` (and `git status --short` for uncommitted edits). If any file listed in the **Coverage record** below changed, follow this skill before calling the change done.

## Coverage record

| Model (`docs/tla/`) | Covered codebase files & symbols | What it verifies | Status at `d096c53e` |
| --- | --- | --- | --- |
| [UsenetPoolAdmission.tla](../../../../docs/tla/UsenetPoolAdmission.tla) ([.cfg](../../../../docs/tla/UsenetPoolAdmission.cfg)) | `crates/usenet/src/nntp/downloads.rs`: `Downloads::acquire`, `Downloads::release`, `Lanes::{fits,blocks,queued}`, `Permit::drop`<br>`crates/usenet/src/nntp/pool.rs`: `Pool::{worker,open,retire}`, `Account::{reserve,release}`, `Connecting::drop`, `Live::drop`, `headroom`, `health_reserve`<br>`crates/usenet/src/nntp/client.rs`: `Client::replace` | Provider connection cap across `Client::replace`, permit & account slot conservation, cancel-safety without leaks, download-queue cap & headroom leaving room for health checks (`FU1c`) and playback, deadlock freedom. | **PASS** (60,021 distinct states) |
| [SegmentCache.tla](../../../../docs/tla/SegmentCache.tla) ([.cfg](../../../../docs/tla/SegmentCache.cfg) / [SegmentCacheOld.cfg](../../../../docs/tla/SegmentCacheOld.cfg)) | `crates/usenet/src/reader/cache.rs`: `Cache::body`, `Cache::flight`, `Landing::drop` | At most one NNTP fetch per live cached article; no duplicate fetch when a concurrent reader misses the lock-free check just before another fetch lands in memory (`Fixed = TRUE` matches the re-check under `inflight.lock()`). | **PASS** (213 distinct states) |
| [UsenetDownloaderJobs.tla](../../../../docs/tla/UsenetDownloaderJobs.tla) ([.cfg](../../../../docs/tla/UsenetDownloaderJobs.cfg); broken variants [UnlockedRekey.cfg](../../../../docs/tla/UsenetDownloaderJobsUnlockedRekey.cfg), [MoveAll.cfg](../../../../docs/tla/UsenetDownloaderJobsMoveAll.cfg)) | `crates/download/src/engine_usenet/mod.rs`: `UsenetEngine::{start_on,add,run,save,write,load,adopt,retire,halt_and_wait,set,download,remove}`<br>`crates/download/src/engine_usenet/runtime.rs`: `UsenetRuntime::{engine,engine_locked,rekey}`, `move_jobs` | Single engine owning/running each job (`<folder>/.jobs/<safe(key)>/`), `on_settled` firing at most once, deleted job never resurrecting `<id>.json` on disk (`disk_lock` + in-memory check), deleted download never recreating files in `job.dir` (per-job `CancellationToken` + awaited `task` before unlink/rmdir), bounded retries (`Fixed = TRUE`). The account change (`rekey`, `OldKey` to `NewKey`): the engines lock is held from the removal of the old engine to the adoption, so no `engine(old)` call starts a second engine on the job (`UnlockedRekey.cfg` must break `SingleEngineRunsJob`); `retire` moves only the jobs the old engine holds, so a download removed meanwhile stays removed (`MoveAll.cfg` must break `RemovedJobNeverResurrectsOnDisk`); a retired engine saves and adds nothing. | **PASS** (952 distinct states); both broken variants fail as required. |
| [UsenetRuntimeSync.tla](../../../../docs/tla/UsenetRuntimeSync.tla) ([.cfg](../../../../docs/tla/UsenetRuntimeSync.cfg)) | `crates/download/src/engine_usenet/runtime.rs`: `UsenetRuntime::{install_locked,sync_providers,sync_from_engines,engine}` | Live NNTP `Client` always converges to the authoritative `synced` providers once concurrent `sync_providers` and `engine` calls finish (`Fixed = TRUE` models the unified `providers: Mutex<ProviderSync>`). | **PASS** (10 distinct states) |
| [UsenetHealthFirstCheck.tla](../../../../docs/tla/UsenetHealthFirstCheck.tla) ([.cfg](../../../../docs/tla/UsenetHealthFirstCheck.cfg) / [Old.cfg](../../../../docs/tla/UsenetHealthFirstCheckOld.cfg)) | `crates/acquisition/src/usenet_health.rs`: `UsenetHealth::{queue_first_checks,tick,check_if_due,check_claimed}`, `never_checked`, `due`, `register_check`, `seed_and_queue`, `Checking::claim` | The first-check task and the timed job both reach a new file; one check at a time per file (`Checking::claim`); a file is removed for missing articles only by a check that read it as due (the 15-minute wait after a first miss is kept). | **PASS** (358 distinct states); `UsenetHealthFirstCheckOld.cfg` (`Recheck = FALSE`, the code before `check_if_due`) must fail `NoEarlyRemoval`. |

## How to run the check

Run one command from the repository root (~2–3 seconds total; requires Java 11+ and `tla2tools.jar` at `~/.local/lib/tla/tla2tools.jar`, or set `JAVA` and `TLA2TOOLS`):

```sh
bash .agents/skills/verify-usenet/scripts/check.sh
```

To run a single model (e.g. after editing only `crates/usenet/src/nntp/`):

```sh
bash .agents/skills/verify-usenet/scripts/check.sh UsenetPoolAdmission
```

**Always read every TLA+ result with the pstack `/statechart` skill.** On a violation, `/statechart` reports each broken invariant's shortest path in plain words. When a check passes, `/statechart` draws how the system moves between states.

## Properties, harm, and bounds

### 1. `UsenetPoolAdmission` (`crates/usenet/src/nntp/{downloads.rs, pool.rs, client.rs}`)
- **Properties & user harm:**
  - `AccountCapNeverExceeded` / `AccountConservation` / `NoAccountLeakAtRest`: Total open + connecting sockets across an account (including retiring pools from `Client::replace`) never exceed `max_connections` and never leak. *Harm:* exceeding the provider's connection limit triggers 502 errors or account bans; leaked slots permanently shrink throughput.
  - `PermitConservation` / `NoPermitLeakAtRest`: Request slots in `Downloads` are strictly conserved even when waiting callers cancel or connects fail. *Harm:* leaked permits hang playback and downloads.
  - `QueueWithinCap` / `HealthNotStarvedByQueue` / `QueueRespectsHeadroom`: The download queue stays within `total - health_reserve` and leaves `stream_headroom + health_reserve` connection slots free so health checks and playback never starve. *Harm:* a busy download queue stalls playback or freezes health checks.
- **Bounds & assumptions:** One provider account, `MaxConn = 4` (activates both `STREAM_HEADROOM_MIN_CONNECTIONS = 4` and `health_reserve(4) = 1`), pipeline depth 1, 4 queue tasks (under symmetry `QueueSym`), 1 health task, 1 stream task, up to 1 `Client::replace`. Does not model multi-provider failover (`Client::body_with` retry loop), circuit breaker timers, DNS resolution, TCP/TLS framing, or request weights > 1.

### 2. `SegmentCache` (`crates/usenet/src/reader/cache.rs`)
- **Properties & user harm:**
  - `FetchedOnce` / `OneInFlight`: While an article is live in memory (not evicted and not failed), at most one provider fetch occurs and at most one flight runs at a time. *Harm:* duplicate NNTP fetches waste connections and bandwidth during concurrent playback/seeking.
- **Bounds & assumptions:** 1 article, 3 concurrent readers, up to `MaxEvictions = 2`, `Fixed = TRUE` (`SegmentCacheOld.cfg` keeps `Fixed = FALSE` as the broken-variant check). Models `Cache::body` (lock-free `memory.get`), `Cache::flight` (under `inflight` mutex, including the second `memory.get` check), `Insert`, `Landing::drop`, and eviction. Does not model `Cache::hedge` (which intentionally races providers outside shared flights) or `Workload` urgency mismatch joining.

### 3. `UsenetDownloaderJobs` (`crates/download/src/engine_usenet/{mod.rs, runtime.rs}`)
- **Properties & user harm:**
  - `SingleEngineRunsJob` / `SettledAtMostOnce`: Only one `UsenetEngine` owns and runs a given job at a time, and `on_settled` fires at most once. *Harm:* two engines running the same job corrupt `.jobs/<key>/<id>.json.tmp` and `.kownip-partial` files, double bandwidth use, and trigger duplicate poller imports.
  - `RemovedJobNeverResurrectsOnDisk` / `RemovedJobNeverWritesDataFiles`: Once `remove(id, delete_files = true)` returns, `<id>.json` is never written back to disk and deleted download files are never recreated. *Harm:* deleted jobs reappear after restart or leave orphaned files on disk.
  - `RetryBounded`: Unavailable-provider retries stay within `MaxRetries`.
- **Bounds & assumptions:** 2 `UsenetEngine`s (`e1`, `e2`) on one `UsenetRuntime` with isolated `<folder>/.jobs/<safe(key)>/` directories (`Fixed = TRUE`; `Fixed = FALSE` models the pre-fix shared `.jobs/`, unlocked `save()`, and uncancelled `remove()`), 1 download-mode job (`on_demand = false`), `MaxRetries = 1`. One account change (`rekey`) from `OldKey = e1` to `NewKey = e2`, in three steps (`RekeyBegin`: out of the map and halted; `RekeyWaited`: `halt_and_wait` returned; `RekeyMove`: `retire`, then `engine(new)` and `adopt`). A grab that still holds the old engine can add to it until `retire`. `SingleEngineRunsJob` does not count a cancelled task (it stops at its next await and writes nothing). `RekeyLocked = FALSE` keeps one variable set for the old key, so the restarted old engine and the halted one share it. Does not model NZB parsing, planner internals, disk-full I/O errors, or `on_demand = true` marker creation.

### 4. `UsenetRuntimeSync` (`crates/download/src/engine_usenet/runtime.rs`)
- **Properties & user harm:**
  - `ClientMatchesInstalled` / `ClientMatchesSyncedAtRest`: Once concurrent `sync_providers` and `engine` calls finish, the live `Client`'s providers match the latest authoritative `synced` providers. *Harm:* editing or deleting a Usenet download client can leave playback and downloads silently pointing at a stale or deleted provider.
- **Bounds & assumptions:** 2 concurrent `sync_providers` callers (`p1`, `p2`) and 1 concurrent `engine("p1")` call (`sync_from_engines`), `Fixed = TRUE` (unified `providers: Mutex<ProviderSync>`; `Fixed = FALSE` models the pre-fix split locks). Does not model `Client::replace` failing on invalid provider config.

### 5. `UsenetHealthFirstCheck` (`crates/acquisition/src/usenet_health.rs`)
- **Properties & user harm:**
  - `OneCheckAtATime`: `Checking::claim` lets one check of a file run at a time; the loser gets `CheckError::Busy`. *Harm:* two checks read the same `misses` and write over each other. Holds.
  - `NoEarlyRemoval`: A file is removed (`act`: blocklist, delete) for missing articles only by a check that read the row as due, so the 15-minute wait after the first miss is kept. *Harm:* an article that has not reached the provider yet (a fresh post, the reason for a `header` import's first check) is blocklisted and deleted in the same minute that it is first seen missing. Holds through `check_if_due`.
- **Bounds & assumptions:** 1 file, 2 checkers (`task` = `usenet-health.check`, `tick` = `usenet-health.run`), the provider may answer `gone` or `ok` at each probe, up to 2 time jumps and 2 runs of the timed job. `Recheck = TRUE` models `check_if_due`: the check returns when the row is not due once it holds the claim. The manual `check_now` is deliberately unguarded. Does not model repair, `inconclusive`, playback misses (`drain_misses`), several files, or the `health_now` lane size.

## Resolved findings (landed through `43a92963`)

All 5 concurrency/logic findings discovered by the initial TLA+ pass were fixed in `b7b0c2a9`, `42f02fb6`, and `43a92963`:
1. `Cache::flight` re-checks `self.memory.get(message_id)` under `self.inflight.lock()` before allocating a generation or starting a duplicate NNTP fetch.
2. `UsenetEngine::jobs_dir` scopes jobs per engine under `<folder>/.jobs/<safe(self.key)>`.
3. `UsenetEngine::{save, remove}` serialize disk mutations under `disk_lock` (re-checking `self.jobs.get(id)` under `disk_lock` before writing).
4. `UsenetEngine::remove` cancels the job's `CancellationToken` and awaits its `run()`/`download()` task before deleting `<id>.json` and `job.dir`, while `download()` checks cancellation and cleans `.kownip-partial` via `PartialGuard`.
5. `UsenetRuntime` merges `synced_providers` and `installed_providers` into one `providers: Mutex<ProviderSync>` so `sync_providers` and `sync_from_engines` update `installed`, `Client`, and `synced` atomically.
6. (health-on-import) The first-check task and the timed job could check a new file twice in a row and remove it without the 15-minute wait. `UsenetHealth::check_if_due` now returns the current row when `next_check_at` is in the future once it holds the claim (test `a_second_automatic_check_waits_for_the_recheck_time`; broken variant `UsenetHealthFirstCheckOld.cfg`).

## How to handle a change or a failure

1. **Check for drift first**: Run `git diff d096c53e..HEAD -- crates/usenet/src/nntp/ crates/usenet/src/reader/cache.rs crates/download/src/engine_usenet/`. Inspect every changed lock scope, await point, guard condition, or state transition against the corresponding TLA+ action.
2. **Update the model to match the code**: Every TLA+ action must remain 1-to-1 with an indivisible step in Rust (one mutex critical section or one atomic operation). If the code splits a lock into two, split the TLA+ action into two; if the code removes a guard, remove it in the model.
3. **Run `check.sh` and inspect with `/statechart`**:
   - **Real bug vs modeling error**: Walk the shortest counterexample line by line against the Rust code. If every step in the counterexample is reachable in the Rust code (e.g. a real await point or lock release allows that interleaving), **it is a real bug** — fix the Rust code (or report the finding). Only adjust the model if a step is genuinely impossible in Rust (and cite the exact lock/ownership invariant that prevents it).
   - **Intentional behavior change**: Update the invariant only when the product requirement itself changed (never to silence a bug), and verify the new invariant fails on a broken variant.
4. **Advance the sync commit**: Once the models faithfully describe the code at `HEAD` and every check matches reality, update `**Sync commit:**` at the top of this file (and the status table) to the verified commit hash.
