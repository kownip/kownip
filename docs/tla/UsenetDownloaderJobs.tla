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
(*                                                                         *)
(* The rekey (`UsenetRuntime::rekey`): a download client's Usenet account  *)
(* changed, so the jobs of engine `OldKey` move to engine `NewKey`. It     *)
(* removes the old engine from the runtime's map, halts it and waits for   *)
(* its job tasks, moves `<id>.json` to the new folder, then starts or      *)
(* reuses the new engine and adopts the moved jobs.                        *)
(* RekeyLocked = TRUE models the code: the engines lock is held from the   *)
(* removal to the adoption, so `engine(old)` (a poll that read the old     *)
(* settings) cannot start an old engine meanwhile. RekeyLocked = FALSE     *)
(* (the first version) let it start one that loads the job before the     *)
(* move, so two engines ran it.                                            *)
(* `UsenetEngine::retire` moves only the jobs the old engine still holds   *)
(* (a job a `remove` let go of stays removed) and, under `disk_lock`,      *)
(* marks the engine retired: it then saves and adds nothing. Until then a  *)
(* grab that holds the old engine can still add a job to it (its task is   *)
(* cancelled at once, as the engine is halted).                            *)
(* HeldOnly = FALSE (the first version) moved every saved file, also of a *)
(* job a `remove` had let go of: the removed download came back.          *)
(* RekeyLocked = FALSE models one old engine instance only: the restarted  *)
(* old engine and the halted one share the variables of OldKey.            *)
(*                                                                         *)
(* The pause (`Gate`, `engine_usenet/control.rs`): `run()` calls           *)
(* `clear_to_go` before every check, and a paused runtime parks the task   *)
(* there (`runPc = "gate"`, `Job::held`) until the pause ends. A resume    *)
(* sends it on to the check (`GateOpen`); a retry of the check goes back   *)
(* to the gate (`PlanUnavailableRetry`). The wait is inside                *)
(* `cancel.run_until_cancelled`, so a `remove` or a `halt_and_wait` (the   *)
(* rekey) does not wait for a pause to end: GateCancellable = TRUE.        *)
(* GateCancellable = FALSE (broken variant) is a held task that ignores    *)
(* the cancel; with a pause that is never lifted (MaxResumes = 0) the      *)
(* removal and the rekey hang: TLC reports a deadlock. A pause in force    *)
(* with a task parked and no removal asked is a valid end state (`Done`).  *)
(* The pause itself (a download held between two reads, the timed end) is  *)
(* `UsenetDownloadControls`.                                               *)
(***************************************************************************)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Engines,     \* {e1, e2} on the same UsenetRuntime
    MaxRetries,  \* e.g. 1
    Fixed,       \* BOOLEAN: TRUE = fixed Rust code, FALSE = broken variant
    OldKey,      \* the engine whose account changed (an element of Engines)
    NewKey,      \* the engine for the new account (an element of Engines)
    RekeyLocked, \* BOOLEAN: the engines lock is held through the rekey
    HeldOnly,    \* BOOLEAN: `retire` moves only the jobs the engine holds
    GateCancellable, \* BOOLEAN: a task held by a pause stops when its job is cancelled
    MaxPauses,   \* pauses of the runtime
    MaxResumes   \* resumes of the runtime

JobStates == {"none", "importing", "downloading", "completed", "failed"}

VARIABLES
    started,      \* [Engines -> BOOLEAN]
    inMem,        \* [Engines -> BOOLEAN]: job present in engine.jobs
    memState,     \* [Engines -> JobStates]
    runPc,        \* [Engines -> {"none", "gate", "planning", "planned", "downloading", "done"}]
    savePending,  \* [Engines -> JobStates]
    cancelled,    \* [Engines -> BOOLEAN]: per-job CancellationToken
    retries,      \* [Engines -> 0..MaxRetries]
    diskJob,      \* [Engines -> JobStates]: per-engine .jobs/<key>/<id>.json
    diskData,     \* BOOLEAN: downloaded file(s) exist in job.dir
    added,        \* BOOLEAN: job was added once
    removing,     \* [Engines -> BOOLEAN]: remove(id, delete_files=TRUE) has begun there
    removed,      \* BOOLEAN: remove(id, delete_files=TRUE) has returned
    settledCount, \* Nat: total on_settled invocations for this job
    rk,           \* the rekey: "idle", "halt" (old engine out of the map,
                  \* tasks stopping), "waited" (tasks done), "done"
    retired,      \* BOOLEAN: the old engine is retired (saves, adds nothing)
    paused,       \* BOOLEAN: `Gate` holds the downloads (`UsenetRuntime::set_pause`)
    pauses,       \* pauses made
    resumes       \* resumes made

gateVars == <<paused, pauses, resumes>>

vars == <<started, inMem, memState, runPc, savePending, cancelled, retries,
          diskJob, diskData, added, removing, removed, settledCount, rk, retired,
          paused, pauses, resumes>>

TypeOK ==
    /\ started \in [Engines -> BOOLEAN]
    /\ inMem \in [Engines -> BOOLEAN]
    /\ memState \in [Engines -> JobStates]
    /\ runPc \in [Engines -> {"none", "gate", "planning", "planned", "downloading", "done"}]
    /\ savePending \in [Engines -> JobStates]
    /\ cancelled \in [Engines -> BOOLEAN]
    /\ retries \in [Engines -> 0..MaxRetries]
    /\ diskJob \in [Engines -> JobStates]
    /\ diskData \in BOOLEAN
    /\ added \in BOOLEAN
    /\ removing \in [Engines -> BOOLEAN]
    /\ removed \in BOOLEAN
    /\ settledCount \in Nat
    /\ rk \in {"idle", "halt", "waited", "done"}
    /\ retired \in BOOLEAN
    /\ paused \in BOOLEAN
    /\ pauses \in 0..MaxPauses
    /\ resumes \in 0..MaxResumes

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
    /\ removing = [e \in Engines |-> FALSE]
    /\ removed = FALSE
    /\ settledCount = 0
    /\ rk = "idle"
    /\ retired = FALSE
    /\ paused = FALSE
    /\ pauses = 0
    /\ resumes = 0

\* Start an engine: `UsenetEngine::start_on` -> `resume()`.
\* Fixed = TRUE reads only `diskJob[e]` (`<folder>/.jobs/<safe(key)>/`).
\* Fixed = FALSE scans the shared `<folder>/.jobs/`, loading any engine's job.
StartEngine(e) ==
    /\ ~started[e]
    \* `engine()` waits for the engines lock, which a rekey holds.
    /\ RekeyLocked => rk \in {"idle", "done"}
    \* The old instance's tasks have stopped before its runPc is reused.
    /\ runPc[e] \in {"none", "done"} /\ savePending[e] = "none"
    /\ started' = [started EXCEPT ![e] = TRUE]
    /\ cancelled' = [cancelled EXCEPT ![e] = FALSE]
    /\ IF Fixed THEN
           IF diskJob[e] # "none" THEN
               /\ inMem' = [inMem EXCEPT ![e] = TRUE]
               /\ memState' = [memState EXCEPT ![e] = diskJob[e]]
               /\ runPc' = [runPc EXCEPT ![e] =
                     IF diskJob[e] = "importing" THEN "gate"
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
                         IF diskJob[src] = "importing" THEN "gate"
                         ELSE IF diskJob[src] = "downloading" THEN "planned"
                         ELSE "done"]
           ELSE
               UNCHANGED <<inMem, memState, runPc>>
    /\ UNCHANGED <<savePending, retries, diskJob, diskData, added, removing, removed, settledCount, rk, retired, gateVars>>

\* `UsenetEngine::add`: inserts job, saves synchronously, spawns `run()`.
AddJob(e) ==
    /\ \/ started[e]
       \/ e = OldKey /\ rk \in {"halt", "waited"} /\ ~retired
    /\ ~added
    /\ added' = TRUE
    /\ inMem' = [inMem EXCEPT ![e] = TRUE]
    /\ memState' = [memState EXCEPT ![e] = "importing"]
    /\ runPc' = [runPc EXCEPT ![e] = "gate"]
    /\ diskJob' = [diskJob EXCEPT ![e] = "importing"]
    /\ UNCHANGED <<started, savePending, cancelled, retries, diskData, removing, removed, settledCount, rk, retired, gateVars>>

\* `run()` before each check: `clear_to_go` returns at once when the runtime is not
\* paused. A paused one parks the task (`Job::held`) until `Resume`.
GateOpen(e) ==
    /\ runPc[e] = "gate"
    /\ ~cancelled[e]
    /\ ~paused
    /\ runPc' = [runPc EXCEPT ![e] = "planning"]
    /\ UNCHANGED <<started, inMem, memState, savePending, cancelled, retries, diskJob, diskData, added, removing, removed, settledCount, rk, retired, gateVars>>

\* `run()` retry on `PlanError::Unavailable`: `continue` goes back to the top of the
\* loop, which waits at the gate again.
PlanUnavailableRetry(e) ==
    /\ runPc[e] = "planning"
    /\ ~cancelled[e]
    /\ inMem[e]
    /\ retries[e] < MaxRetries
    /\ retries' = [retries EXCEPT ![e] = @ + 1]
    /\ savePending' = [savePending EXCEPT ![e] = "importing"]
    /\ runPc' = [runPc EXCEPT ![e] = "gate"]
    /\ UNCHANGED <<started, inMem, memState, cancelled, diskJob, diskData, added, removing, removed, settledCount, rk, retired, gateVars>>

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
    /\ UNCHANGED <<started, inMem, memState, cancelled, retries, diskJob, diskData, added, removing, removed, settledCount, rk, retired, gateVars>>

\* `save()` writes `.tmp` and renames to `<id>.json`.
\* Fixed = TRUE acquires `disk_lock` and re-checks `inMem[e]` before writing.
\* Fixed = FALSE writes unconditionally using the earlier unlocked snapshot.
SaveFlush(e) ==
    /\ savePending[e] # "none"
    /\ savePending' = [savePending EXCEPT ![e] = "none"]
    /\ IF Fixed THEN
           diskJob' = IF inMem[e] /\ ~(e = OldKey /\ retired)
                        THEN [diskJob EXCEPT ![e] = savePending[e]]
                        ELSE diskJob
       ELSE
           diskJob' = [diskJob EXCEPT ![e] = savePending[e]]
    /\ UNCHANGED <<started, inMem, memState, runPc, cancelled, retries, diskData, added, removing, removed, settledCount, rk, retired, gateVars>>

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
    /\ UNCHANGED <<started, inMem, cancelled, retries, diskJob, diskData, added, removing, removed, settledCount, rk, retired, gateVars>>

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
    /\ UNCHANGED <<started, inMem, cancelled, retries, diskJob, added, removing, removed, rk, retired, gateVars>>

\* Fixed = TRUE: `job.cancel.cancel()` stops `run()` / `download()` at any await
\* (aborting pending save/download work cleanly without touching disk), also the one
\* held by a pause (`clear_to_go` waits inside `run_until_cancelled`).
\* GateCancellable = FALSE: the held task ignores the cancel.
CancelRun(e) ==
    /\ Fixed
    /\ cancelled[e]
    /\ runPc[e] \in {"planning", "planned", "downloading"}
                    \union (IF GateCancellable THEN {"gate"} ELSE {})
    /\ runPc' = [runPc EXCEPT ![e] = "done"]
    /\ savePending' = [savePending EXCEPT ![e] = "none"]
    /\ UNCHANGED <<started, inMem, memState, cancelled, retries, diskJob, diskData, added, removing, removed, settledCount, rk, retired, gateVars>>

\* Fixed = TRUE: Step 1 of `remove(id, delete_files=TRUE)`:
\* removes from `self.jobs` and cancels `job.cancel`.
RemoveStart(e) ==
    /\ Fixed
    /\ started[e]
    /\ inMem[e]
    /\ ~cancelled[e]
    /\ ~removed
    /\ inMem' = [inMem EXCEPT ![e] = FALSE]
    /\ memState' = [memState EXCEPT ![e] = "none"]
    /\ cancelled' = [cancelled EXCEPT ![e] = TRUE]
    /\ removing' = [removing EXCEPT ![e] = TRUE]
    /\ UNCHANGED <<started, runPc, savePending, retries, diskJob, diskData, added, removed, settledCount, rk, retired, gateVars>>

\* Fixed = TRUE: Step 2 of `remove(id, delete_files=TRUE)`:
\* `task.await` completed (`runPc[e] = "done"` and any `savePending[e]` drained),
\* then unlinks `<id>.json` under `disk_lock` and deletes `job.dir`.
RemoveFinish(e) ==
    /\ Fixed
    /\ removing[e]
    /\ cancelled[e]
    /\ ~removed
    /\ runPc[e] \in {"none", "done"}
    /\ savePending[e] = "none"
    /\ removed' = TRUE
    /\ diskJob' = [diskJob EXCEPT ![e] = "none"]
    /\ diskData' = FALSE
    /\ UNCHANGED <<started, inMem, memState, runPc, savePending, cancelled, retries, added, removing, settledCount, rk, retired, gateVars>>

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
    /\ UNCHANGED <<started, runPc, savePending, cancelled, retries, added, removing, settledCount, rk, retired, gateVars>>

\* The engine loads a saved job state (`start_on` or `adopt`).
LoadState(st) ==
    IF st = "importing" THEN "gate"
    ELSE IF st = "downloading" THEN "planned"
    ELSE "done"

\* `rekey` step 1: removes the old engine from the map and cancels its job
\* tasks (`halt_and_wait`). The engine object keeps its `jobs` until it is
\* dropped, so a save already under way still writes (SaveFlush).
RekeyBegin ==
    /\ Fixed
    /\ rk = "idle"
    /\ ~removed
    /\ rk' = "halt"
    /\ started' = [started EXCEPT ![OldKey] = FALSE]
    /\ cancelled' = [cancelled EXCEPT ![OldKey] = TRUE]
    /\ UNCHANGED <<inMem, memState, runPc, savePending, retries, diskJob, diskData, added, removing, removed, settledCount, retired, gateVars>>

\* `rekey` step 2: `halt_and_wait` returns: the tasks it collected stopped.
RekeyWaited ==
    /\ rk = "halt"
    /\ runPc[OldKey] \in {"none", "done"}
    /\ savePending[OldKey] = "none"
    /\ rk' = "waited"
    /\ UNCHANGED <<started, inMem, memState, runPc, savePending, cancelled, retries, diskJob, diskData, added, removing, removed, settledCount, retired, gateVars>>

\* `rekey` step 3: `retire` (under `disk_lock`: mark retired, move the jobs
\* the engine holds, delete the other files), the old engine is dropped,
\* then `engine(new)` (starts it, loading its folder, or reuses it) and
\* `adopt` (loads the moved jobs it does not hold).
RekeyMove ==
    /\ rk = "waited"
    /\ rk' = "done"
    /\ retired' = TRUE
    /\ LET st == IF inMem[OldKey] \/ ~HeldOnly THEN diskJob[OldKey] ELSE "none"
           newDisk == IF st # "none" THEN st ELSE diskJob[NewKey]
       IN  /\ diskJob' = [diskJob EXCEPT ![OldKey] = "none", ![NewKey] = newDisk]
           /\ started' = [started EXCEPT ![NewKey] = TRUE]
           /\ IF newDisk # "none" /\ ~inMem[NewKey]
                  /\ (started[NewKey] \/ (runPc[NewKey] \in {"none", "done"} /\ savePending[NewKey] = "none"))
              THEN /\ inMem' = [inMem EXCEPT ![OldKey] = started[OldKey] /\ @, ![NewKey] = TRUE]
                   /\ memState' = [memState EXCEPT ![OldKey] = IF started[OldKey] THEN @ ELSE "none", ![NewKey] = newDisk]
                   /\ runPc' = [runPc EXCEPT ![NewKey] = LoadState(newDisk)]
              ELSE /\ inMem' = [inMem EXCEPT ![OldKey] = started[OldKey] /\ @]
                   /\ memState' = [memState EXCEPT ![OldKey] = IF started[OldKey] THEN @ ELSE "none"]
                   /\ UNCHANGED runPc
    /\ UNCHANGED <<savePending, cancelled, retries, diskData, added, removing, removed, settledCount, gateVars>>

\* `UsenetRuntime::set_pause`: downloads are held until `Resume`.
Pause ==
    /\ ~paused
    /\ pauses < MaxPauses
    /\ paused' = TRUE
    /\ pauses' = pauses + 1
    /\ UNCHANGED <<started, inMem, memState, runPc, savePending, cancelled, retries, diskJob, diskData, added, removing, removed, settledCount, rk, retired, resumes>>

\* `set_pause(None)`, or a timed pause that has run out.
Resume ==
    /\ paused
    /\ resumes < MaxResumes
    /\ paused' = FALSE
    /\ resumes' = resumes + 1
    /\ UNCHANGED <<started, inMem, memState, runPc, savePending, cancelled, retries, diskJob, diskData, added, removing, removed, settledCount, rk, retired, pauses>>

\* End state. A pause that stays in force may leave a task parked at the gate, as long as
\* nobody asked it to stop: that is a held download, not a hang.
Done ==
    /\ added
    /\ rk \in {"idle", "done"}
    /\ \A e \in Engines :
           (runPc[e] \in {"none", "done"}
            \/ (paused /\ runPc[e] = "gate" /\ ~cancelled[e]))
           /\ savePending[e] = "none"
    /\ \A e \in Engines : cancelled[e] => (removed \/ (e = OldKey /\ rk = "done"))
    /\ UNCHANGED vars

Next ==
    \/ \E e \in Engines :
           StartEngine(e) \/ AddJob(e) \/ GateOpen(e) \/ PlanUnavailableRetry(e)
           \/ PlanOkSnapshot(e) \/ SaveFlush(e)
           \/ StartDownload(e) \/ DownloadWriteData(e)
           \/ CancelRun(e) \/ RemoveStart(e) \/ RemoveFinish(e) \/ RemoveLegacy(e)
    \/ RekeyBegin \/ RekeyWaited \/ RekeyMove
    \/ Pause \/ Resume
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Invariants ----

\* At most one engine runs the job at a time.
\* A cancelled task does not count: it stops at its next await and writes
\* nothing (DownloadWriteData and SaveFlush need it not cancelled or held).
SingleEngineRunsJob ==
    Cardinality({e \in Engines : runPc[e] \in {"gate", "planning", "planned", "downloading"}
                                 /\ ~cancelled[e]}) <= 1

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
