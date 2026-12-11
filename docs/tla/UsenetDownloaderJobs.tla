------------------------ MODULE UsenetDownloaderJobs ------------------------
(***************************************************************************)
(* Job lifecycle, persistence, removal, and multi-engine resume in the     *)
(* built-in Usenet downloader (`crates/download/src/engine_usenet/mod.rs`  *)
(* and `crates/download/src/engine_usenet/runtime.rs`).                    *)
(*                                                                         *)
(* Models one `UsenetRuntime` with two `UsenetEngine`s (`e1`, `e2`)        *)
(* and one download-mode job (`on_demand = FALSE`).                        *)
(*                                                                         *)
(* Fixed = FALSE models the pre-fix code:                                  *)
(*   - All engines share `<folder>/.jobs/`, so `StartEngine(e2)` loads     *)
(*     `e1`'s unfinished job and spawns a second `run()`.                  *)
(*   - `save()` drops `jobs` lock before writing `<id>.json`, letting a    *)
(*     removed job resurrect on disk.                                      *)
(*   - `remove()` does not cancel `run()`/`download()`, letting            *)
(*     `download()` recreate data files after `remove_dir_all`.            *)
(*                                                                         *)
(* Fixed = TRUE models the fixed Rust code:                                *)
(*   - Each engine isolates its jobs under `<folder>/.jobs/<safe(key)>/`.  *)
(*   - `save()` holds `disk_lock` and re-checks `jobs` before writing.     *)
(*   - `remove()` removes from `jobs`, cancels `job.cancel`, awaits the    *)
(*     job task to exit, then unlinks `<id>.json` under `disk_lock` and    *)
(*     deletes `job.dir`.                                                  *)
(***************************************************************************)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Engines,     \* {e1, e2} on the same UsenetRuntime
    MaxRetries,  \* e.g. 1
    Fixed        \* BOOLEAN: TRUE = fixed Rust code, FALSE = broken variant

JobStates == {"none", "importing", "downloading", "completed", "failed"}

VARIABLES
    started,      \* [Engines -> BOOLEAN]
    inMem,        \* [Engines -> BOOLEAN]: job present in engine.jobs
    memState,     \* [Engines -> JobStates]
    runPc,        \* [Engines -> {"none", "planning", "planned", "downloading", "done"}]
    savePending,  \* [Engines -> JobStates]
    cancelled,    \* [Engines -> BOOLEAN]: per-job CancellationToken
    retries,      \* [Engines -> 0..MaxRetries]
    diskJob,      \* [Engines -> JobStates]: per-engine .jobs/<key>/<id>.json
    diskData,     \* BOOLEAN: downloaded file(s) exist in job.dir
    added,        \* BOOLEAN: job was added once
    removed,      \* BOOLEAN: remove(id, delete_files=TRUE) has returned
    settledCount  \* Nat: total on_settled invocations for this job

vars == <<started, inMem, memState, runPc, savePending, cancelled, retries,
          diskJob, diskData, added, removed, settledCount>>

TypeOK ==
    /\ started \in [Engines -> BOOLEAN]
    /\ inMem \in [Engines -> BOOLEAN]
    /\ memState \in [Engines -> JobStates]
    /\ runPc \in [Engines -> {"none", "planning", "planned", "downloading", "done"}]
    /\ savePending \in [Engines -> JobStates]
    /\ cancelled \in [Engines -> BOOLEAN]
    /\ retries \in [Engines -> 0..MaxRetries]
    /\ diskJob \in [Engines -> JobStates]
    /\ diskData \in BOOLEAN
    /\ added \in BOOLEAN
    /\ removed \in BOOLEAN
    /\ settledCount \in Nat

Init ==
    /\ started = [e \in Engines |-> FALSE]
    /\ inMem = [e \in Engines |-> FALSE]
    /\ memState = [e \in Engines |-> "none"]
    /\ runPc = [e \in Engines |-> "none"]
    /\ savePending = [e \in Engines |-> "none"]
    /\ cancelled = [e \in Engines |-> FALSE]
    /\ retries = [e \in Engines |-> 0]
    /\ diskJob = [e \in Engines |-> "none"]
    /\ diskData = FALSE
    /\ added = FALSE
    /\ removed = FALSE
    /\ settledCount = 0

\* Start an engine: `UsenetEngine::start_on` -> `resume()`.
\* Fixed = TRUE reads only `diskJob[e]` (`<folder>/.jobs/<safe(key)>/`).
\* Fixed = FALSE scans the shared `<folder>/.jobs/`, loading any engine's job.
StartEngine(e) ==
    /\ ~started[e]
    /\ started' = [started EXCEPT ![e] = TRUE]
    /\ IF Fixed THEN
           IF diskJob[e] # "none" THEN
               /\ inMem' = [inMem EXCEPT ![e] = TRUE]
               /\ memState' = [memState EXCEPT ![e] = diskJob[e]]
               /\ runPc' = [runPc EXCEPT ![e] =
                     IF diskJob[e] = "importing" THEN "planning"
                     ELSE IF diskJob[e] = "downloading" THEN "planned"
                     ELSE "done"]
           ELSE
               UNCHANGED <<inMem, memState, runPc>>
       ELSE
           IF \E src \in Engines : diskJob[src] # "none" THEN
               LET src == CHOOSE s \in Engines : diskJob[s] # "none"
               IN  /\ inMem' = [inMem EXCEPT ![e] = TRUE]
                   /\ memState' = [memState EXCEPT ![e] = diskJob[src]]
                   /\ runPc' = [runPc EXCEPT ![e] =
                         IF diskJob[src] = "importing" THEN "planning"
                         ELSE IF diskJob[src] = "downloading" THEN "planned"
                         ELSE "done"]
           ELSE
               UNCHANGED <<inMem, memState, runPc>>
    /\ UNCHANGED <<savePending, cancelled, retries, diskJob, diskData, added, removed, settledCount>>

\* `UsenetEngine::add`: inserts job, saves synchronously, spawns `run()`.
AddJob(e) ==
    /\ started[e]
    /\ ~added
    /\ added' = TRUE
    /\ inMem' = [inMem EXCEPT ![e] = TRUE]
    /\ memState' = [memState EXCEPT ![e] = "importing"]
    /\ runPc' = [runPc EXCEPT ![e] = "planning"]
    /\ diskJob' = [diskJob EXCEPT ![e] = "importing"]
    /\ UNCHANGED <<started, savePending, cancelled, retries, diskData, removed, settledCount>>

\* `run()` retry on `PlanError::Unavailable`.
PlanUnavailableRetry(e) ==
    /\ runPc[e] = "planning"
    /\ ~cancelled[e]
    /\ inMem[e]
    /\ retries[e] < MaxRetries
    /\ retries' = [retries EXCEPT ![e] = @ + 1]
    /\ savePending' = [savePending EXCEPT ![e] = "importing"]
    /\ UNCHANGED <<started, inMem, memState, runPc, cancelled, diskJob, diskData, added, removed, settledCount>>

\* `run()` finishes `plan()` -> updates `j.files` under `jobs` lock, prepares `save()`.
PlanOkSnapshot(e) ==
    /\ runPc[e] = "planning"
    /\ ~cancelled[e]
    /\ savePending[e] = "none"
    /\ runPc' = [runPc EXCEPT ![e] = "planned"]
    /\ IF inMem[e] THEN
           savePending' = [savePending EXCEPT ![e] = memState[e]]
       ELSE
           UNCHANGED savePending
    /\ UNCHANGED <<started, inMem, memState, cancelled, retries, diskJob, diskData, added, removed, settledCount>>

\* `save()` writes `.tmp` and renames to `<id>.json`.
\* Fixed = TRUE acquires `disk_lock` and re-checks `inMem[e]` before writing.
\* Fixed = FALSE writes unconditionally using the earlier unlocked snapshot.
SaveFlush(e) ==
    /\ savePending[e] # "none"
    /\ savePending' = [savePending EXCEPT ![e] = "none"]
    /\ IF Fixed THEN
           diskJob' = IF inMem[e]
                        THEN [diskJob EXCEPT ![e] = savePending[e]]
                        ELSE diskJob
       ELSE
           diskJob' = [diskJob EXCEPT ![e] = savePending[e]]
    /\ UNCHANGED <<started, inMem, memState, runPc, cancelled, retries, diskData, added, removed, settledCount>>

\* `run()` sets `Downloading` and `download()` reads `job.dir` once.
StartDownload(e) ==
    /\ runPc[e] = "planned"
    /\ ~cancelled[e]
    /\ savePending[e] = "none"
    /\ IF inMem[e] THEN
           /\ memState' = [memState EXCEPT ![e] = "downloading"]
           /\ savePending' = [savePending EXCEPT ![e] = "downloading"]
           /\ runPc' = [runPc EXCEPT ![e] = "downloading"]
       ELSE
           /\ runPc' = [runPc EXCEPT ![e] = "done"]
           /\ UNCHANGED <<memState, savePending>>
    /\ UNCHANGED <<started, inMem, cancelled, retries, diskJob, diskData, added, removed, settledCount>>

\* `download()` writes target file and renames from `.kownip-partial`.
\* Fixed = TRUE checks `cancel.is_cancelled()` before creating/renaming target files.
\* Fixed = FALSE writes unconditionally without checking removal/cancellation.
DownloadWriteData(e) ==
    /\ runPc[e] = "downloading"
    /\ Fixed => ~cancelled[e]
    /\ diskData' = TRUE
    /\ runPc' = [runPc EXCEPT ![e] = "done"]
    /\ IF inMem[e] THEN
           /\ memState' = [memState EXCEPT ![e] = "completed"]
           /\ savePending' = [savePending EXCEPT ![e] = "completed"]
           /\ settledCount' = settledCount + 1
       ELSE
           UNCHANGED <<memState, savePending, settledCount>>
    /\ UNCHANGED <<started, inMem, cancelled, retries, diskJob, added, removed>>

\* Fixed = TRUE: `job.cancel.cancel()` stops `run()` / `download()` at any await
\* (aborting pending save/download work cleanly without touching disk).
CancelRun(e) ==
    /\ Fixed
    /\ cancelled[e]
    /\ runPc[e] \in {"planning", "planned", "downloading"}
    /\ runPc' = [runPc EXCEPT ![e] = "done"]
    /\ savePending' = [savePending EXCEPT ![e] = "none"]
    /\ UNCHANGED <<started, inMem, memState, cancelled, retries, diskJob, diskData, added, removed, settledCount>>

\* Fixed = TRUE: Step 1 of `remove(id, delete_files=TRUE)`:
\* removes from `self.jobs` and cancels `job.cancel`.
RemoveStart(e) ==
    /\ Fixed
    /\ inMem[e]
    /\ ~cancelled[e]
    /\ ~removed
    /\ inMem' = [inMem EXCEPT ![e] = FALSE]
    /\ memState' = [memState EXCEPT ![e] = "none"]
    /\ cancelled' = [cancelled EXCEPT ![e] = TRUE]
    /\ UNCHANGED <<started, runPc, savePending, retries, diskJob, diskData, added, removed, settledCount>>

\* Fixed = TRUE: Step 2 of `remove(id, delete_files=TRUE)`:
\* `task.await` completed (`runPc[e] = "done"` and any `savePending[e]` drained),
\* then unlinks `<id>.json` under `disk_lock` and deletes `job.dir`.
RemoveFinish(e) ==
    /\ Fixed
    /\ cancelled[e]
    /\ ~removed
    /\ runPc[e] \in {"none", "done"}
    /\ savePending[e] = "none"
    /\ removed' = TRUE
    /\ diskJob' = [diskJob EXCEPT ![e] = "none"]
    /\ diskData' = FALSE
    /\ UNCHANGED <<started, inMem, memState, runPc, savePending, cancelled, retries, added, settledCount>>

\* Fixed = FALSE: legacy `remove(id, delete_files=TRUE)` removes from `self.jobs`
\* and deletes `<id>.json` and `job.dir` without cancelling or awaiting `run()`.
RemoveLegacy(e) ==
    /\ ~Fixed
    /\ inMem[e]
    /\ ~removed
    /\ removed' = TRUE
    /\ inMem' = [inMem EXCEPT ![e] = FALSE]
    /\ memState' = [memState EXCEPT ![e] = "none"]
    /\ diskJob' = [x \in Engines |-> "none"]
    /\ diskData' = FALSE
    /\ UNCHANGED <<started, runPc, savePending, cancelled, retries, added, settledCount>>

Done ==
    /\ added
    /\ \A e \in Engines : runPc[e] \in {"none", "done"} /\ savePending[e] = "none"
    /\ \A e \in Engines : cancelled[e] => removed
    /\ UNCHANGED vars

Next ==
    \/ \E e \in Engines :
           StartEngine(e) \/ AddJob(e) \/ PlanUnavailableRetry(e)
           \/ PlanOkSnapshot(e) \/ SaveFlush(e)
           \/ StartDownload(e) \/ DownloadWriteData(e)
           \/ CancelRun(e) \/ RemoveStart(e) \/ RemoveFinish(e) \/ RemoveLegacy(e)
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Invariants ----

\* At most one engine runs the job at a time.
SingleEngineRunsJob ==
    Cardinality({e \in Engines : runPc[e] \in {"planning", "planned", "downloading"}}) <= 1

\* `on_settled` fires at most once for the job.
SettledAtMostOnce == settledCount <= 1

\* Once removed, `<id>.json` is never written back to disk (no zombie resurrection on restart).
RemovedJobNeverResurrectsOnDisk ==
    removed => \A e \in Engines : diskJob[e] = "none"

\* Once removed with delete_files=TRUE, the download does not recreate data files on disk.
RemovedJobNeverWritesDataFiles == removed => ~diskData

\* Retries never exceed MaxRetries.
RetryBounded == \A e \in Engines : retries[e] <= MaxRetries

=============================================================================
