------------------------- MODULE UsenetRuntimeSync -------------------------
(***************************************************************************)
(* Provider synchronization in `UsenetRuntime`                             *)
(* (`crates/download/src/engine_usenet/runtime.rs`).                       *)
(*                                                                         *)
(* Fixed = FALSE models the pre-fix split locks (`synced_providers` and    *)
(* `installed_providers`):                                                 *)
(*   - `sync_providers(servers)`: writes `synced_providers` under lock 1,  *)
(*     releases lock 1, then installs under lock 2.                        *)
(*   - `engine(server)` -> `sync_from_engines()`: reads lock 1, releases,  *)
(*     then installs under lock 2.                                         *)
(*                                                                         *)
(* Fixed = TRUE models the unified `providers: Mutex<ProviderSync>`:       *)
(*   - `sync_providers(servers)` updates `installed`, `client`, and        *)
(*     `synced` in a single atomic mutex critical section.                 *)
(*   - `sync_from_engines()` checks `synced = "none"` and updates          *)
(*     `installed`/`client` in a single atomic mutex critical section.     *)
(*                                                                         *)
(* Property: once all in-flight sync/engine calls finish and               *)
(* `sync_providers` has run, the live NNTP `client` must match the         *)
(* authoritative `synced_providers` list (never stuck on stale providers). *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
    SyncCallersP1, \* callers wanting provider set "p1"
    SyncCallersP2, \* callers wanting provider set "p2"
    Fixed          \* BOOLEAN: TRUE = unified mutex, FALSE = split locks

SyncCallers == SyncCallersP1 \cup SyncCallersP2
WantOf(c) == IF c \in SyncCallersP1 THEN "p1" ELSE "p2"

ProviderSets == {"empty", "p1", "p2"}

VARIABLES
    synced,     \* "none" | "p1" | "p2" (`providers.synced`)
    installed,  \* "empty" | "p1" | "p2" (`providers.installed`)
    client,     \* "empty" | "p1" | "p2" (live `self.client` pools)
    syncPc,     \* [SyncCallers -> {"idle", "wrote_synced", "done"}]
    enginePc    \* "idle" | "checked_unsynced" | "done" (one `engine("p1")` call)

vars == <<synced, installed, client, syncPc, enginePc>>

TypeOK ==
    /\ synced \in {"none", "p1", "p2"}
    /\ installed \in ProviderSets
    /\ client \in ProviderSets
    /\ syncPc \in [SyncCallers -> {"idle", "wrote_synced", "done"}]
    /\ enginePc \in {"idle", "checked_unsynced", "done"}

Init ==
    /\ synced = "none"
    /\ installed = "empty"
    /\ client = "empty"
    /\ syncPc = [c \in SyncCallers |-> "idle"]
    /\ enginePc = "idle"

\* Fixed = TRUE: `sync_providers` updates `installed`, `client`, and `synced`
\* under the single `self.providers` mutex.
SyncWriteAndInstall(c) ==
    /\ Fixed
    /\ syncPc[c] = "idle"
    /\ IF installed # WantOf(c) THEN
           /\ installed' = WantOf(c)
           /\ client' = WantOf(c)
       ELSE
           UNCHANGED <<installed, client>>
    /\ synced' = WantOf(c)
    /\ syncPc' = [syncPc EXCEPT ![c] = "done"]
    /\ UNCHANGED enginePc

\* Fixed = TRUE: `engine("p1")` -> `sync_from_engines()` checks `synced` and
\* installs `"p1"` under the single `self.providers` mutex.
EngineSyncFromEngines ==
    /\ Fixed
    /\ enginePc = "idle"
    /\ IF synced = "none" /\ installed # "p1" THEN
           /\ installed' = "p1"
           /\ client' = "p1"
       ELSE
           UNCHANGED <<installed, client>>
    /\ enginePc' = "done"
    /\ UNCHANGED <<synced, syncPc>>

\* Fixed = FALSE: Step 1 of `sync_providers`: sets `synced_providers`, drops lock.
SyncWriteSynced(c) ==
    /\ ~Fixed
    /\ syncPc[c] = "idle"
    /\ synced' = WantOf(c)
    /\ syncPc' = [syncPc EXCEPT ![c] = "wrote_synced"]
    /\ UNCHANGED <<installed, client, enginePc>>

\* Fixed = FALSE: Step 2 of `sync_providers`: acquires `installed_providers` lock
\* and calls `client.replace(want)`.
SyncInstall(c) ==
    /\ ~Fixed
    /\ syncPc[c] = "wrote_synced"
    /\ IF installed # WantOf(c) THEN
           /\ installed' = WantOf(c)
           /\ client' = WantOf(c)
       ELSE
           UNCHANGED <<installed, client>>
    /\ syncPc' = [syncPc EXCEPT ![c] = "done"]
    /\ UNCHANGED <<synced, enginePc>>

\* Fixed = FALSE: Step 1 of `engine("p1")` -> `sync_from_engines()`:
\* sees `synced_providers.is_none()`, drops lock, prepares to install `"p1"`.
EngineCheckSynced ==
    /\ ~Fixed
    /\ enginePc = "idle"
    /\ IF synced = "none" THEN
           enginePc' = "checked_unsynced"
       ELSE
           enginePc' = "done"
    /\ UNCHANGED <<synced, installed, client, syncPc>>

\* Fixed = FALSE: Step 2 of `sync_from_engines()`: calls `install_providers(["p1"])`.
EngineInstall ==
    /\ ~Fixed
    /\ enginePc = "checked_unsynced"
    /\ IF installed # "p1" THEN
           /\ installed' = "p1"
           /\ client' = "p1"
       ELSE
           UNCHANGED <<installed, client>>
    /\ enginePc' = "done"
    /\ UNCHANGED <<synced, syncPc>>

Done ==
    /\ \A c \in SyncCallers : syncPc[c] = "done"
    /\ enginePc = "done"
    /\ UNCHANGED vars

Next ==
    \/ \E c \in SyncCallers :
           SyncWriteAndInstall(c) \/ SyncWriteSynced(c) \/ SyncInstall(c)
    \/ EngineSyncFromEngines \/ EngineCheckSynced \/ EngineInstall
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Invariants ----

\* `installed_providers` always matches what is installed in `client`.
ClientMatchesInstalled == client = installed

\* Once no sync/engine call is mid-flight, if `sync_providers` ran, the live
\* NNTP client MUST hold the authoritative `synced_providers` set.
ClientMatchesSyncedAtRest ==
    (/\ \A c \in SyncCallers : syncPc[c] \in {"idle", "done"}
     /\ enginePc \in {"idle", "done"}
     /\ synced # "none")
        => client = synced

=============================================================================
