------------------------ MODULE UsenetDownloaderJobs ------------------------
(***************************************************************************)
(* Job lifecycle, persistence, removal and restart of one built-in Usenet  *)
(* downloader (`crates/download/src/engine_usenet/mod.rs`, `runtime.rs`).  *)
(*                                                                         *)
(* One download client, so one jobs folder `<folder>/.jobs/<client id>/`   *)
(* (`diskJob`), and one download-mode job (`on_demand = FALSE`). The       *)
(* registry `UsenetRuntimes` holds at most one `UsenetRuntime` per client  *)
(* id (`ensure` under the `runtimes` lock), each with one `UsenetEngine`.  *)
(* `Engines` are the engine instances of that client over time: `First`    *)
(* is started by `ensure`; `Second` by an `ensure` after `First` left the  *)
(* map. An instance out of the map lives on while its job tasks run (they  *)
(* hold the `Arc`), with its own `jobs` map and its own `disk_lock`.       *)
(*                                                                         *)
(* `ensure`, `stop` and `remove` hold the registry's `decided` lock from   *)
(* their decision to their end (`lock`); a start waits for it.             *)
(* `UsenetRuntimes::stop` (client switched off): out of the map,           *)
(* `shut_down` cancels `stopped` (the parent of every job token), then     *)
(* `halt_and_wait` closes the engine's `InFlight` (an `add` or `remove`    *)
(* that has not entered is refused) and waits until no add, remove or job  *)
(* task is in flight (`InFlightZero`). An add enters before it parses the  *)
(* NZB (`AddEnter`) and writes later (`AddWrite`); the job task it spawns  *)
(* counts as part of it (`Working::also`).                                 *)
(* HaltWaitsInFlight = FALSE (broken variant, the code before `72ae7bd6`): *)
(* nothing is refused, and the wait is for the tasks of the jobs in the    *)
(* engine's map when it is called (`waitJob`), not a job a `remove`        *)
(* already took out (finding 10).                                          *)
(* StopWaits = FALSE (broken variant): `stop` before `4c41ca01`, which     *)
(* returned at once (finding 8).                                           *)
(* `UsenetRuntimes::remove` (client deleted), with a runtime: out of the   *)
(* map, `shut_down`, `halt_and_wait` (`DelWaited`), `retire` (under        *)
(* `disk_lock`: mark retired, delete `.jobs/<client id>/`). Without one:   *)
(* `remove_dir_all` of the folder (`DelNoRuntime`). No `ensure` after a    *)
(* delete here: a caller that read the client before the delete is         *)
(* `UsenetRuntimeSync`.                                                    *)
(* RetireMarks = FALSE (broken variant): `retire` deletes the folder but   *)
(* does not mark the engine retired, so an `add` from a grab that still    *)
(* holds the engine writes `<id>.json` back.                               *)
(*                                                                         *)
(* The download writes its files with `tokio::fs` awaits that are not     *)
(* inside `run_until_cancelled` (`create`, `write_all`, `flush`, the last  *)
(* `rename`): `WriteStart` (the `is_cancelled()` check before them),       *)
(* `WriteBack` (back to the read loop, which observes the cancel),         *)
(* `WriteFinish` (the last `rename` returned: `download` returns `Ok` and  *)
(* `run` calls `set(Completed)`, which saves and fires `on_settled` when   *)
(* the job is in the instance's map; no cancel check on the way).          *)
(* `Checkpoint`: the download saves the job with its checkpoint (every     *)
(* `CHECKPOINT_BYTES`, and once more when a cancel stops it, after the     *)
(* `flush`/`sync_data` of the partial, which do not observe the cancel):   *)
(* a `save` from the task, cancelled or not. The partial file itself is    *)
(* not modelled: a cancel keeps it, `remove` deletes it after the task     *)
(* ended (with `job.dir` here), `retire` deletes it with the jobs.         *)
(*                                                                         *)
(* A post that is repaired or unpacked (`engine_usenet/unpack.rs`) takes   *)
(* the same steps. Its fetches are the download. Its work on the disk      *)
(* (`on_disk`: `spawn_blocking`, which the task waits for even when it is  *)
(* cancelled) and the moves from `<id>.work/ready` to `job.dir` are        *)
(* `WriteStart`..`WriteBack`, the last move is in `WriteFinish`. It also   *)
(* tries again when the providers are unavailable                          *)
(* (`DownloadUnavailableRetry`). Not modelled: the work folder `<id>.work` *)
(* (the task deletes it once the job is over, `remove` after the task      *)
(* ended, `resume` when no job needs it, `retire` with the jobs) and the   *)
(* line for an active place (`active.rs`), a wait before the gate inside   *)
(* `run_until_cancelled`, as the gate is.                                  *)
(*                                                                         *)
(* Fixed = FALSE models the code before findings 3 and 4: `save()` writes  *)
(* outside `disk_lock` without re-checking `jobs`, `remove()` neither      *)
(* cancels nor waits, `download()` writes without a cancel check.          *)
(*                                                                         *)
(* The pause (`Gate`, `engine_usenet/control.rs`): `run()` calls           *)
(* `clear_to_go` before every check, and a paused downloader parks the     *)
(* task there (`runPc = "gate"`, `Job::held`) until the pause ends. A      *)
(* retry of the check goes back to the gate (`PlanUnavailableRetry`). The  *)
(* wait is inside `cancel.run_until_cancelled`, so a `remove`, a `stop` or *)
(* a delete does not wait for a pause to end: GateCancellable = TRUE.      *)
(* GateCancellable = FALSE (broken variant) is a held task that ignores    *)
(* the cancel; with a pause that is never lifted (MaxResumes = 0) a task   *)
(* is left parked for ever: TLC reports a deadlock. `paused` is the        *)
(* client's stored pause; each new runtime's gate starts from it          *)
(* (`flow.gate.set(config.pause)` before the engine loads its jobs). A     *)
(* pause in force with a task parked and no removal asked is a valid end   *)
(* state (`Done`). The pause of a running download is                     *)
(* `UsenetDownloadControls`.                                               *)
(***************************************************************************)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Engines,         \* engine instances of the client over time: {First, Second}
    First,           \* started first
    Second,          \* started by an `ensure` once First is out of the map
    MaxRetries,      \* e.g. 1
    Fixed,           \* BOOLEAN: TRUE = the code since findings 3 and 4
    RetireMarks,     \* BOOLEAN: `retire` marks the engine retired under `disk_lock`
    GateCancellable, \* BOOLEAN: a task held by a pause stops when its job is cancelled
    StopWaits,       \* BOOLEAN: `stop` holds `decided` until the collected tasks ended
    HaltWaitsInFlight, \* BOOLEAN: `halt_and_wait` closes `InFlight` and waits for it (the code)
    MaxStops,        \* `stop` calls (the client switched off)
    MaxPauses,       \* pauses of the client
    MaxResumes       \* resumes of the client

JobStates == {"none", "importing", "downloading", "completed", "failed"}
RunPcs == {"none", "gate", "planning", "planned", "downloading", "writing", "done"}

VARIABLES
    started,      \* [Engines -> BOOLEAN]: in the registry's map
    begun,        \* [Engines -> BOOLEAN]: started once
    retired,      \* [Engines -> BOOLEAN]: `disk_lock` holds true
    inMem,        \* [Engines -> BOOLEAN]: job present in engine.jobs
    memState,     \* [Engines -> JobStates]
    runPc,        \* [Engines -> RunPcs]: the job's task on that instance
    savePending,  \* [Engines -> JobStates]
    cancelled,    \* [Engines -> BOOLEAN]: the job's CancellationToken there
    retries,      \* [Engines -> 0..MaxRetries]
    diskJob,      \* JobStates: `.jobs/<client id>/<id>.json`
    diskData,     \* BOOLEAN: downloaded file(s) exist in job.dir
    added,        \* BOOLEAN: job was added once
    stops,        \* `stop` calls made
    removing,     \* [Engines -> BOOLEAN]: remove(id, delete_files=TRUE) has begun there
    removed,      \* BOOLEAN: remove(id, delete_files=TRUE) has returned
    settledCount, \* Nat: `on_settled` calls for this job
    del,          \* the delete of the client: "idle", "halt", "waited", "done"
    delOf,        \* the instance the delete took out of the map
    lock,         \* the `decided` lock: "free", "stop", "del"
    halted,       \* the instance the stop or delete holding `lock` halted
    waitJob,      \* BOOLEAN: its `halt_and_wait` collected the job's task
    closed,       \* [Engines -> BOOLEAN]: its `InFlight` is closed
    addPc,        \* [Engines -> "none" | "entered" | "done"]: the grab's `add` there
    paused,       \* BOOLEAN: the client's pause
    pauses,       \* pauses made
    resumes       \* resumes made

gateVars == <<paused, pauses, resumes>>
regVars == <<started, begun, retired, del, delOf, stops, lock, halted, waitJob, closed, addPc>>
jobVars == <<inMem, memState, runPc, savePending, cancelled, retries, removing>>

vars == <<regVars, jobVars, diskJob, diskData, added, removed, settledCount, gateVars>>

TypeOK ==
    /\ started \in [Engines -> BOOLEAN]
    /\ begun \in [Engines -> BOOLEAN]
    /\ retired \in [Engines -> BOOLEAN]
    /\ inMem \in [Engines -> BOOLEAN]
    /\ memState \in [Engines -> JobStates]
    /\ runPc \in [Engines -> RunPcs]
    /\ savePending \in [Engines -> JobStates]
    /\ cancelled \in [Engines -> BOOLEAN]
    /\ retries \in [Engines -> 0..MaxRetries]
    /\ diskJob \in JobStates
    /\ diskData \in BOOLEAN
    /\ added \in BOOLEAN
    /\ stops \in 0..MaxStops
    /\ removing \in [Engines -> BOOLEAN]
    /\ removed \in BOOLEAN
    /\ settledCount \in Nat
    /\ del \in {"idle", "halt", "waited", "done"}
    /\ delOf \in Engines
    /\ lock \in {"free", "stop", "del"}
    /\ halted \in Engines
    /\ waitJob \in BOOLEAN
    /\ closed \in [Engines -> BOOLEAN]
    /\ addPc \in [Engines -> {"none", "entered", "done"}]
    /\ paused \in BOOLEAN
    /\ pauses \in 0..MaxPauses
    /\ resumes \in 0..MaxResumes

Init ==
    /\ started = [e \in Engines |-> FALSE]
    /\ begun = [e \in Engines |-> FALSE]
    /\ retired = [e \in Engines |-> FALSE]
    /\ inMem = [e \in Engines |-> FALSE]
    /\ memState = [e \in Engines |-> "none"]
    /\ runPc = [e \in Engines |-> "none"]
    /\ savePending = [e \in Engines |-> "none"]
    /\ cancelled = [e \in Engines |-> FALSE]
    /\ retries = [e \in Engines |-> 0]
    /\ diskJob = "none"
    /\ diskData = FALSE
    /\ added = FALSE
    /\ stops = 0
    /\ removing = [e \in Engines |-> FALSE]
    /\ removed = FALSE
    /\ settledCount = 0
    /\ del = "idle"
    /\ delOf = First
    /\ lock = "free"
    /\ halted = First
    /\ waitJob = FALSE
    /\ closed = [e \in Engines |-> FALSE]
    /\ addPc = [e \in Engines |-> "none"]
    /\ paused = FALSE
    /\ pauses = 0
    /\ resumes = 0

\* The engine loads a saved job state (`resume`).
LoadState(st) ==
    IF st = "importing" THEN "gate"
    ELSE IF st = "downloading" THEN "planned"
    ELSE "done"

\* An instance's task has returned (nothing of it runs or writes any more).
Quiet(e) == runPc[e] \in {"none", "done"} /\ savePending[e] = "none"

\* No add, remove or job task of the instance in flight (`InFlight` count 0).
InFlightZero(e) ==
    /\ Quiet(e)
    /\ addPc[e] # "entered"
    /\ ~(removing[e] /\ ~removed)

\* What `halt_and_wait` waits for.
HaltDone(e) == IF HaltWaitsInFlight THEN InFlightZero(e) ELSE (waitJob => Quiet(e))

\* `UsenetRuntimes::ensure` when the client's runtime is not in the map:
\* `UsenetRuntime::start` -> `UsenetEngine::start_on` -> `resume()`, which loads
\* `.jobs/<client id>/` and starts the unfinished job.
StartEngine(e) ==
    /\ \A x \in Engines : ~started[x]
    /\ ~begun[e]
    /\ e # First => begun[First]
    /\ del = "idle"
    /\ lock = "free"
    /\ started' = [started EXCEPT ![e] = TRUE]
    /\ begun' = [begun EXCEPT ![e] = TRUE]
    /\ IF diskJob # "none" THEN
           /\ inMem' = [inMem EXCEPT ![e] = TRUE]
           /\ memState' = [memState EXCEPT ![e] = diskJob]
           /\ runPc' = [runPc EXCEPT ![e] = LoadState(diskJob)]
       ELSE
           UNCHANGED <<inMem, memState, runPc>>
    /\ UNCHANGED <<retired, del, delOf, stops, lock, halted, waitJob, closed, addPc, savePending, cancelled, retries, removing, diskJob,
                   diskData, added, removed, settledCount, gateVars>>

\* `UsenetRuntimes::stop`: takes `decided`, out of the map, `shut_down` cancels the
\* engine's tasks, `halt_and_wait` collects the tasks of the jobs in its map.
Stop(e) ==
    /\ started[e]
    /\ lock = "free"
    /\ stops < MaxStops
    /\ stops' = stops + 1
    /\ started' = [started EXCEPT ![e] = FALSE]
    /\ cancelled' = [cancelled EXCEPT ![e] = TRUE]
    /\ lock' = IF StopWaits THEN "stop" ELSE "free"
    /\ halted' = e
    /\ waitJob' = inMem[e]
    /\ closed' = IF HaltWaitsInFlight THEN [closed EXCEPT ![e] = TRUE] ELSE closed
    /\ UNCHANGED <<begun, retired, del, delOf, addPc, inMem, memState, runPc, savePending,
                   retries, removing, diskJob, diskData, added, removed, settledCount,
                   gateVars>>

\* `halt_and_wait` returned: the collected tasks ended; `stop` lets go of `decided`.
StopDone ==
    /\ lock = "stop"
    /\ HaltDone(halted)
    /\ lock' = "free"
    /\ UNCHANGED <<started, begun, retired, del, delOf, stops, halted, waitJob, closed, addPc, jobVars,
                   diskJob, diskData, added, removed, settledCount, gateVars>>

\* `UsenetEngine::add` (a grab that got the engine from `start`, maybe out of the
\* map since): `in_flight.enter()`, refused once the engine is halting.
AddEnter(e) ==
    /\ begun[e]
    /\ ~added
    /\ HaltWaitsInFlight => ~closed[e]
    /\ added' = TRUE
    /\ addPc' = [addPc EXCEPT ![e] = "entered"]
    /\ UNCHANGED <<started, begun, retired, del, delOf, stops, lock, halted, waitJob,
                   closed, jobVars, diskJob, diskData, removed, settledCount, gateVars>>

\* The NZB parsed: under `disk_lock`, refused when retired; inserts the job, writes
\* `<id>.json`, spawns `run()` (counted with the add). On a halted engine the job's
\* token is born cancelled.
AddWrite(e) ==
    /\ addPc[e] = "entered"
    /\ addPc' = [addPc EXCEPT ![e] = "done"]
    /\ IF retired[e]
       THEN UNCHANGED <<inMem, memState, runPc, cancelled, diskJob>>
       ELSE /\ inMem' = [inMem EXCEPT ![e] = TRUE]
            /\ memState' = [memState EXCEPT ![e] = "importing"]
            /\ runPc' = [runPc EXCEPT ![e] = "gate"]
            /\ cancelled' = [cancelled EXCEPT ![e] = ~started[e]]
            /\ diskJob' = "importing"
    /\ UNCHANGED <<started, begun, retired, del, delOf, stops, lock, halted, waitJob,
                   closed, savePending, retries, removing, added, diskData, removed,
                   settledCount, gateVars>>

\* `run()` before each check: `clear_to_go` returns at once when not paused. A paused
\* one parks the task (`Job::held`) until `Resume`.
GateOpen(e) ==
    /\ runPc[e] = "gate"
    /\ ~cancelled[e]
    /\ ~paused
    /\ runPc' = [runPc EXCEPT ![e] = "planning"]
    /\ UNCHANGED <<regVars, inMem, memState, savePending, cancelled, retries, removing,
                   diskJob, diskData, added, removed, settledCount, gateVars>>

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
    /\ UNCHANGED <<regVars, inMem, memState, cancelled, removing, diskJob, diskData,
                   added, removed, settledCount, gateVars>>

\* `download_post()` retry on `FetchError::Unavailable`: `schedule_retry` saves the job,
\* which waits and starts from its turn and the gate again. It is not checked again
\* then: going through "planning" here only adds steps, as after a restart.
DownloadUnavailableRetry(e) ==
    /\ runPc[e] = "downloading"
    /\ ~cancelled[e]
    /\ inMem[e]
    /\ savePending[e] = "none"
    /\ retries[e] < MaxRetries
    /\ retries' = [retries EXCEPT ![e] = @ + 1]
    /\ savePending' = [savePending EXCEPT ![e] = memState[e]]
    /\ runPc' = [runPc EXCEPT ![e] = "gate"]
    /\ UNCHANGED <<regVars, inMem, memState, cancelled, removing, diskJob, diskData,
                   added, removed, settledCount, gateVars>>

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
    /\ UNCHANGED <<regVars, inMem, memState, cancelled, retries, removing, diskJob,
                   diskData, added, removed, settledCount, gateVars>>

\* `save()` writes `.tmp` and renames to `<id>.json`.
\* Fixed = TRUE: under the instance's `disk_lock`, not when retired, and `write`
\* re-checks the instance's `jobs`. Fixed = FALSE writes the earlier snapshot.
SaveFlush(e) ==
    /\ savePending[e] # "none"
    /\ savePending' = [savePending EXCEPT ![e] = "none"]
    /\ IF Fixed THEN
           diskJob' = IF inMem[e] /\ ~retired[e] THEN savePending[e] ELSE diskJob
       ELSE
           diskJob' = savePending[e]
    /\ UNCHANGED <<regVars, inMem, memState, runPc, cancelled, retries, removing,
                   diskData, added, removed, settledCount, gateVars>>

\* `run()` sets `Downloading` (saved) and `download()` reads `job.dir` once.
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
    /\ UNCHANGED <<regVars, inMem, cancelled, retries, removing, diskJob, diskData,
                   added, removed, settledCount, gateVars>>

\* `download()` saves the job with its checkpoint: `checkpoint` (`save`) from the
\* read loop, or from `keep` once a cancel stopped it. A removed job is not in the
\* instance's map, so nothing is prepared (and `write` re-checks under `disk_lock`).
Checkpoint(e) ==
    /\ runPc[e] = "downloading"
    /\ savePending[e] = "none"
    /\ inMem[e]
    /\ savePending' = [savePending EXCEPT ![e] = memState[e]]
    /\ UNCHANGED <<regVars, inMem, memState, runPc, cancelled, retries, removing, diskJob,
                   diskData, added, removed, settledCount, gateVars>>

\* `download()`: `cancel.is_cancelled()` read, then a `tokio::fs` await (`create`,
\* `write_all`, `flush`, `rename`) that the cancel does not interrupt.
\* Fixed = FALSE: no cancel check.
WriteStart(e) ==
    /\ runPc[e] = "downloading"
    /\ Fixed => ~cancelled[e]
    /\ runPc' = [runPc EXCEPT ![e] = "writing"]
    /\ UNCHANGED <<regVars, inMem, memState, savePending, cancelled, retries, removing,
                   diskJob, diskData, added, removed, settledCount, gateVars>>

\* The write returned; the loop goes on to the next read (which observes a cancel).
WriteBack(e) ==
    /\ runPc[e] = "writing"
    /\ runPc' = [runPc EXCEPT ![e] = "downloading"]
    /\ UNCHANGED <<regVars, inMem, memState, savePending, cancelled, retries, removing,
                   diskJob, diskData, added, removed, settledCount, gateVars>>

\* The last `rename` returned: the file is in `job.dir`, `download()` returns `Ok`, and
\* `run()` calls `set(Completed)`: when the job is in this instance's `jobs`, it is
\* saved and `on_settled` fires. No cancel check on the way.
WriteFinish(e) ==
    /\ runPc[e] = "writing"
    /\ diskData' = TRUE
    /\ runPc' = [runPc EXCEPT ![e] = "done"]
    /\ IF inMem[e] THEN
           /\ memState' = [memState EXCEPT ![e] = "completed"]
           /\ savePending' = [savePending EXCEPT ![e] = "completed"]
           /\ settledCount' = settledCount + 1
       ELSE
           UNCHANGED <<memState, savePending, settledCount>>
    /\ UNCHANGED <<regVars, inMem, cancelled, retries, removing, diskJob, added, removed,
                   gateVars>>

\* Fixed = TRUE: the task observes `job.cancel` at an await inside
\* `run_until_cancelled` (the gate when GateCancellable, the retry sleep, `plan`, the
\* read, `charge`) or at an `is_cancelled()` check, and returns without writing.
CancelRun(e) ==
    /\ Fixed
    /\ cancelled[e]
    /\ runPc[e] \in {"planning", "planned", "downloading"}
                    \union (IF GateCancellable THEN {"gate"} ELSE {})
    /\ runPc' = [runPc EXCEPT ![e] = "done"]
    /\ savePending' = [savePending EXCEPT ![e] = "none"]
    /\ UNCHANGED <<regVars, inMem, memState, cancelled, retries, removing, diskJob,
                   diskData, added, removed, settledCount, gateVars>>

\* Fixed = TRUE: Step 1 of `remove(id, delete_files=TRUE)` on the engine `ensure`
\* returns: removes from `self.jobs` and cancels `job.cancel`.
RemoveStart(e) ==
    /\ Fixed
    /\ started[e]
    /\ HaltWaitsInFlight => ~closed[e]
    /\ inMem[e]
    /\ ~cancelled[e]
    /\ ~removed
    /\ inMem' = [inMem EXCEPT ![e] = FALSE]
    /\ memState' = [memState EXCEPT ![e] = "none"]
    /\ cancelled' = [cancelled EXCEPT ![e] = TRUE]
    /\ removing' = [removing EXCEPT ![e] = TRUE]
    /\ UNCHANGED <<regVars, runPc, savePending, retries, diskJob, diskData, added,
                   removed, settledCount, gateVars>>

\* Fixed = TRUE: Step 2: `task.await` returned, then `<id>.json` is unlinked under
\* `disk_lock` and `job.dir` deleted.
RemoveFinish(e) ==
    /\ Fixed
    /\ removing[e]
    /\ ~removed
    /\ Quiet(e)
    /\ removed' = TRUE
    /\ diskJob' = "none"
    /\ diskData' = FALSE
    /\ UNCHANGED <<regVars, jobVars, added, settledCount, gateVars>>

\* Fixed = FALSE: `remove(id, delete_files=TRUE)` removes from `self.jobs` and deletes
\* `<id>.json` and `job.dir` without cancelling or awaiting `run()`.
RemoveLegacy(e) ==
    /\ ~Fixed
    /\ started[e]
    /\ inMem[e]
    /\ ~removed
    /\ removed' = TRUE
    /\ inMem' = [inMem EXCEPT ![e] = FALSE]
    /\ memState' = [memState EXCEPT ![e] = "none"]
    /\ diskJob' = "none"
    /\ diskData' = FALSE
    /\ UNCHANGED <<regVars, runPc, savePending, cancelled, retries, removing, added,
                   settledCount, gateVars>>

\* `UsenetRuntimes::remove` with a runtime: out of the map, `shut_down` (cancel),
\* `halt_and_wait` begins.
DelBegin(e) ==
    /\ del = "idle"
    /\ lock = "free"
    /\ started[e]
    /\ del' = "halt" /\ delOf' = e
    /\ lock' = "del" /\ halted' = e /\ waitJob' = inMem[e]
    /\ closed' = IF HaltWaitsInFlight THEN [closed EXCEPT ![e] = TRUE] ELSE closed
    /\ started' = [started EXCEPT ![e] = FALSE]
    /\ cancelled' = [cancelled EXCEPT ![e] = TRUE]
    /\ UNCHANGED <<begun, retired, stops, addPc, inMem, memState, runPc, savePending, retries,
                   removing, diskJob, diskData, added, removed, settledCount, gateVars>>

\* `halt_and_wait` returned: the job tasks it collected stopped.
DelWaited ==
    /\ del = "halt"
    /\ HaltDone(delOf)
    /\ del' = "waited"
    /\ UNCHANGED <<started, begun, retired, delOf, stops, lock, halted, waitJob, closed, addPc, jobVars, diskJob, diskData, added,
                   removed, settledCount, gateVars>>

\* `retire`: under `disk_lock`, mark retired (RetireMarks) and delete the jobs folder.
DelRetire ==
    /\ del = "waited"
    /\ del' = "done"
    /\ retired' = IF RetireMarks THEN [retired EXCEPT ![delOf] = TRUE] ELSE retired
    /\ diskJob' = "none"
    /\ lock' = "free"
    /\ UNCHANGED <<started, begun, delOf, stops, halted, waitJob, closed, addPc, jobVars, diskData, added, removed,
                   settledCount, gateVars>>

\* `UsenetRuntimes::remove` without a runtime (switched off): delete the folder.
DelNoRuntime ==
    /\ del = "idle"
    /\ lock = "free"
    /\ \A e \in Engines : ~started[e]
    /\ del' = "done"
    /\ diskJob' = "none"
    /\ UNCHANGED <<started, begun, retired, delOf, stops, lock, halted, waitJob, closed, addPc, jobVars, diskData, added, removed,
                   settledCount, gateVars>>

\* `set_pause` of the client.
Pause ==
    /\ ~paused
    /\ pauses < MaxPauses
    /\ paused' = TRUE
    /\ pauses' = pauses + 1
    /\ UNCHANGED <<regVars, jobVars, diskJob, diskData, added, removed, settledCount,
                   resumes>>

\* `set_pause(None)`, or a timed pause that has run out.
Resume ==
    /\ paused
    /\ resumes < MaxResumes
    /\ paused' = FALSE
    /\ resumes' = resumes + 1
    /\ UNCHANGED <<regVars, jobVars, diskJob, diskData, added, removed, settledCount,
                   pauses>>

\* End state. A pause that stays in force may leave a task parked at the gate, as long as
\* nobody asked it to stop: that is a held download, not a hang.
Done ==
    /\ added \/ del = "done"
    /\ del \in {"idle", "done"}
    /\ lock = "free"
    /\ \A e \in Engines :
           /\ \/ runPc[e] \in {"none", "done"}
              \/ paused /\ runPc[e] = "gate" /\ ~cancelled[e]
           /\ savePending[e] = "none"
           /\ removing[e] => removed
           /\ addPc[e] # "entered"
    /\ UNCHANGED vars

Next ==
    \/ \E e \in Engines :
           StartEngine(e) \/ Stop(e) \/ AddEnter(e) \/ AddWrite(e) \/ GateOpen(e) \/ PlanUnavailableRetry(e)
           \/ DownloadUnavailableRetry(e)
           \/ PlanOkSnapshot(e) \/ SaveFlush(e)
           \/ StartDownload(e) \/ Checkpoint(e) \/ WriteStart(e) \/ WriteBack(e) \/ WriteFinish(e)
           \/ CancelRun(e) \/ RemoveStart(e) \/ RemoveFinish(e) \/ RemoveLegacy(e)
           \/ DelBegin(e)
    \/ StopDone \/ DelWaited \/ DelRetire \/ DelNoRuntime
    \/ Pause \/ Resume
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Invariants ----

\* At most one engine runs the job at a time.
\* A cancelled task does not count: it stops at its next await that observes the
\* cancel (`writing` is not one: SettledAtMostOnce sees what it does).
SingleEngineRunsJob ==
    Cardinality({e \in Engines : runPc[e] \in {"gate", "planning", "planned", "downloading"}
                                 /\ ~cancelled[e]}) <= 1

\* `on_settled` fires at most once for the job.
SettledAtMostOnce == settledCount <= 1

\* Once removed, `<id>.json` is never written back to disk (no zombie resurrection on restart).
RemovedJobNeverResurrectsOnDisk == removed => diskJob = "none"

\* Once removed with delete_files=TRUE, the download does not recreate data files on disk.
RemovedJobNeverWritesDataFiles == removed => ~diskData

\* Once the client is deleted (`UsenetRuntimes::remove` returned), its jobs folder
\* holds no job: a retired engine saves and adds nothing.
DeletedDownloaderLeavesNoJob == del = "done" => diskJob = "none"

\* Retries never exceed MaxRetries.
RetryBounded == \A e \in Engines : retries[e] <= MaxRetries

=============================================================================
