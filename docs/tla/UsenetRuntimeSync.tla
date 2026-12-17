------------------------- MODULE UsenetRuntimeSync -------------------------
(***************************************************************************)
(* Keeping a built-in Usenet downloader in step with its stored client    *)
(* (`crates/acquisition/src/downloaders.rs` `sync`, `run`, `for_stream`;   *)
(* `crates/download/src/engine_usenet/runtime.rs`                          *)
(* `UsenetRuntimes::{syncing, ensure, start, stop, remove}`,               *)
(* `UsenetRuntime::apply`; `engine_usenet/mod.rs` `BuiltinUsenet::engine`). *)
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
(* (`sync_downloaders`). `sync` holds `syncing` from `list_clients` to its *)
(* last change (`Syncs`); for this client: gone -> `remove`, off ->        *)
(* `stop`, else `ensure` with what it read. Each records the decision in   *)
(* `decided` under its lock (`dec`). A grab, a poll or a stream            *)
(* (`Callers`) reads the client, awaits other work, then                   *)
(* `BuiltinUsenet::engine` (refused when the connection it read is off) or *)
(* `for_stream` calls `start`: `None` when the decision is not to run, the *)
(* running downloader as it is, else one started on the decided config.    *)
(*                                                                         *)
(* Broken variants: SyncsSerialized = FALSE (no `syncing` lock) and        *)
(* StartStale = TRUE (`start` installs the caller's config, the `ensure`   *)
(* of the adapter before `4c41ca01`): finding 9.                           *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
    Syncs,           \* `sync` calls, one per administrator change
    Callers,         \* grabs, polls, streams that read the client earlier
    MaxEdits,        \* administrator changes
    SyncsSerialized, \* BOOLEAN: `sync` holds `syncing` (TRUE = the code)
    StartStale       \* BOOLEAN: callers install what they read (FALSE = the code)

Rows == {"A", "B", "off", "gone"}

VARIABLES
    stored,  \* the client's row
    rt,      \* "none" | "A" | "B": the downloader the registry runs for it
    dec,     \* "none" | "A" | "B": `decided` for it (the last sync's decision)
    lk,      \* the `syncing` lock: "free" or the sync holding it
    edits,   \* changes made
    spc,     \* [Syncs -> "idle" | "ready" | "read" | "done"]
    srd,     \* [Syncs -> the row it read]
    cpc,     \* [Callers -> "idle" | "read" | "done"]
    crd      \* [Callers -> the row it read]

vars == <<stored, rt, dec, lk, edits, spc, srd, cpc, crd>>

TypeOK ==
    /\ stored \in Rows
    /\ rt \in {"none", "A", "B"}
    /\ dec \in {"none", "A", "B"}
    /\ lk \in Syncs \union {"free"}
    /\ edits \in 0..MaxEdits
    /\ spc \in [Syncs -> {"idle", "ready", "read", "done"}]
    /\ srd \in [Syncs -> Rows]
    /\ cpc \in [Callers -> {"idle", "read", "done"}]
    /\ crd \in [Callers -> Rows]

\* The client starts enabled on "A", its downloader running (a `sync` at start).
Init ==
    /\ stored = "A"
    /\ rt = "A"
    /\ dec = "A"
    /\ lk = "free"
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
    /\ UNCHANGED <<rt, dec, lk, srd, cpc, crd>>

\* `sync`: takes `syncing`, then `list_clients`.
SyncRead(y) ==
    /\ spc[y] = "ready"
    /\ SyncsSerialized => lk = "free"
    /\ lk' = IF SyncsSerialized THEN y ELSE lk
    /\ spc' = [spc EXCEPT ![y] = "read"]
    /\ srd' = [srd EXCEPT ![y] = stored]
    /\ UNCHANGED <<stored, rt, dec, edits, cpc, crd>>

\* `sync` for this client: `remove`, `stop`, or `run` -> `ensure`, each recording
\* the decision under `decided`; then `syncing` is let go.
SyncApply(y) ==
    /\ spc[y] = "read"
    /\ spc' = [spc EXCEPT ![y] = "done"]
    /\ rt' = Want(srd[y])
    /\ dec' = Want(srd[y])
    /\ lk' = IF SyncsSerialized THEN "free" ELSE lk
    /\ UNCHANGED <<stored, edits, srd, cpc, crd>>

\* A grab, poll or stream reads the client.
CallerRead(g) ==
    /\ cpc[g] = "idle"
    /\ cpc' = [cpc EXCEPT ![g] = "read"]
    /\ crd' = [crd EXCEPT ![g] = stored]
    /\ UNCHANGED <<stored, rt, dec, lk, edits, spc, srd>>

\* `BuiltinUsenet::engine` / `for_stream`: refused when the connection it read is off
\* (and nothing asks for a client it found gone); else `start` under `decided`:
\* nothing when the decision is not to run, the running one as it is, else one on
\* the decided config. StartStale: the caller's config is installed.
CallerApply(g) ==
    /\ cpc[g] = "read"
    /\ cpc' = [cpc EXCEPT ![g] = "done"]
    /\ rt' = IF crd[g] \notin {"A", "B"} THEN rt
             ELSE IF StartStale THEN crd[g]
             ELSE IF dec = "none" THEN rt
             ELSE IF rt # "none" THEN rt
             ELSE dec
    /\ UNCHANGED <<stored, dec, lk, edits, spc, srd, crd>>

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
