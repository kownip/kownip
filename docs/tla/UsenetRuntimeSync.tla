------------------------- MODULE UsenetRuntimeSync -------------------------
(***************************************************************************)
(* Keeping a built-in Usenet downloader in step with its stored client    *)
(* (`crates/acquisition/src/downloaders.rs` `sync`, `run`, `for_stream`;   *)
(* `crates/download/src/engine_usenet/runtime.rs`                          *)
(* `UsenetRuntimes::{ensure, stop, remove}`, `UsenetRuntime::apply`;       *)
(* `engine_usenet/mod.rs` `BuiltinUsenet::engine`).                        *)
(*                                                                         *)
(* One client. `stored` is its row: enabled on account set "A" or "B",     *)
(* "off" (switched off) or "gone" (deleted). `rt` is what the registry     *)
(* runs for it: "none" or the accounts its NNTP client holds. `ensure`     *)
(* runs under the `runtimes` lock: it starts the runtime on the accounts   *)
(* it was given, or `apply` replaces the running one's accounts (`client`  *)
(* and `installed` change in one critical section under `installed`), so  *)
(* each is one step here.                                                  *)
(*                                                                         *)
(* An administrator's change stores the row, then calls `sync`             *)
(* (`sync_downloaders`). `sync` reads every client (`list_clients`), then  *)
(* for this one: gone -> `remove`, off -> `stop`, else `ensure` with what  *)
(* it read (`Syncs`). A grab, a poll or a stream (`Callers`) reads the     *)
(* client (`get_client`, `on_demand_clients`), awaits other work (the NZB  *)
(* from the indexer, other clients' items), then `BuiltinUsenet::engine`   *)
(* refuses when the connection it read is off, else `ensure`s it; a client *)
(* it found gone is not ensured.                                           *)
(*                                                                         *)
(* ReadInLock = FALSE is the code: what `ensure` installs is what the      *)
(* caller read before it took the lock. ReadInLock = TRUE (not the code:   *)
(* the shape `apply_controls` already has for the pause and the limit)     *)
(* reads the row inside the lock.                                          *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
    Syncs,       \* `sync` calls, one per administrator change
    Callers,     \* grabs, polls, streams that read the client earlier
    MaxEdits,    \* administrator changes
    ReadInLock   \* BOOLEAN: FALSE = the code

Rows == {"A", "B", "off", "gone"}

VARIABLES
    stored,  \* the client's row
    rt,      \* "none" | "A" | "B": the downloader the registry runs for it
    edits,   \* changes made
    spc,     \* [Syncs -> "idle" | "ready" | "read" | "done"]
    srd,     \* [Syncs -> the row it read]
    cpc,     \* [Callers -> "idle" | "read" | "done"]
    crd      \* [Callers -> the row it read]

vars == <<stored, rt, edits, spc, srd, cpc, crd>>

TypeOK ==
    /\ stored \in Rows
    /\ rt \in {"none", "A", "B"}
    /\ edits \in 0..MaxEdits
    /\ spc \in [Syncs -> {"idle", "ready", "read", "done"}]
    /\ srd \in [Syncs -> Rows]
    /\ cpc \in [Callers -> {"idle", "read", "done"}]
    /\ crd \in [Callers -> Rows]

\* The client starts enabled on "A", its downloader running (a `sync` at start).
Init ==
    /\ stored = "A"
    /\ rt = "A"
    /\ edits = 0
    /\ spc = [y \in Syncs |-> "idle"]
    /\ srd = [y \in Syncs |-> "A"]
    /\ cpc = [g \in Callers |-> "idle"]
    /\ crd = [g \in Callers |-> "A"]

\* What the registry should run for a row.
Want(row) == IF row \in {"A", "B"} THEN row ELSE "none"

\* An administrator stores a change (PUT, the switch, DELETE) and its route calls
\* `sync` afterwards: the next idle sync becomes ready.
Edit(v) ==
    /\ edits < MaxEdits
    /\ stored # "gone"
    /\ v # stored
    /\ \E y \in Syncs :
           /\ spc[y] = "idle"
           /\ spc' = [spc EXCEPT ![y] = "ready"]
    /\ stored' = v
    /\ edits' = edits + 1
    /\ UNCHANGED <<rt, srd, cpc, crd>>

\* `sync`: `list_clients`.
SyncRead(y) ==
    /\ spc[y] = "ready"
    /\ spc' = [spc EXCEPT ![y] = "read"]
    /\ srd' = [srd EXCEPT ![y] = stored]
    /\ UNCHANGED <<stored, rt, edits, cpc, crd>>

\* `sync` for this client: `remove`, `stop`, or `run` -> `ensure`.
SyncApply(y) ==
    /\ spc[y] = "read"
    /\ spc' = [spc EXCEPT ![y] = "done"]
    /\ rt' = Want(IF ReadInLock THEN stored ELSE srd[y])
    /\ UNCHANGED <<stored, edits, srd, cpc, crd>>

\* A grab, poll or stream reads the client.
CallerRead(g) ==
    /\ cpc[g] = "idle"
    /\ cpc' = [cpc EXCEPT ![g] = "read"]
    /\ crd' = [crd EXCEPT ![g] = stored]
    /\ UNCHANGED <<stored, rt, edits, spc, srd>>

\* `BuiltinUsenet::engine`: refused when the connection it read is off (and nothing
\* asks for a client it found gone); else `ensure` with that connection.
CallerApply(g) ==
    /\ cpc[g] = "read"
    /\ cpc' = [cpc EXCEPT ![g] = "done"]
    /\ rt' = IF crd[g] \notin {"A", "B"} THEN rt
             ELSE IF ReadInLock THEN Want(stored)
             ELSE crd[g]
    /\ UNCHANGED <<stored, edits, spc, srd, crd>>

AtRest ==
    /\ \A y \in Syncs : spc[y] \in {"idle", "done"}
    /\ \A g \in Callers : cpc[g] \in {"idle", "done"}

Done == AtRest /\ UNCHANGED vars

Next ==
    \/ \E v \in Rows : Edit(v)
    \/ \E y \in Syncs : SyncRead(y) \/ SyncApply(y)
    \/ \E g \in Callers : CallerRead(g) \/ CallerApply(g)
    \/ Done

Spec == Init /\ [][Next]_vars

\* Once every `sync`, grab, poll and stream under way has finished, the downloader
\* runs on the stored client's accounts, and does not run when the client is switched
\* off or deleted. Harm: an edit of the accounts, a switch-off or a delete leaves
\* downloads and playback on a stale or deleted account (or a switched-off client
\* downloading), until the next change of a client or a restart.
RunningMatchesStoredAtRest == AtRest => rt = Want(stored)

=============================================================================
\* Real code: `crates/acquisition/src/downloaders.rs`, `crates/download/src/engine_usenet/{runtime.rs, mod.rs}`
