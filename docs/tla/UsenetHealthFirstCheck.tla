------------------------ MODULE UsenetHealthFirstCheck ------------------------
(***************************************************************************)
(* One new Usenet file that two automatic paths can check                  *)
(* (`crates/acquisition/src/usenet_health.rs`).                            *)
(*                                                                         *)
(*   - `Task`: the first-check task `usenet-health.check`                  *)
(*     (`queue_first_checks` -> `register_check` -> `check`). It is queued *)
(*     for a file the scan found, with `state = unknown`, no check yet,    *)
(*     and `next_check_at <= now` (`never_checked`).                       *)
(*   - `Tick`: the timed job `usenet-health.run` (`tick`). It takes the    *)
(*     ids that are due (`due`) once, then calls `check(id)` on each.      *)
(*                                                                         *)
(* `check` claims the file (`Checking::claim`: a second caller gets        *)
(* `CheckError::Busy`), reads the row (`target`: state, misses), probes    *)
(* the provider, and writes the result computed from what it read.         *)
(*                                                                         *)
(* A miss is `suspect` with the next check due in 15 minutes; a second     *)
(* miss is `unhealthy`, which blocklists and removes the file. The wait    *)
(* exists so that an article that has not reached the provider yet (a      *)
(* fresh post) is not taken for a gone one.                                *)
(*                                                                         *)
(* Recheck = TRUE models the code: `check_if_due` gives up when the row is *)
(* no longer due once it holds the claim. Recheck = FALSE models the code  *)
(* before: neither path looked at `due` again (`UsenetHealthFirstCheckOld`,*)
(* the broken variant: it must fail `NoEarlyRemoval`).                     *)
(***************************************************************************)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Recheck,    \* BOOLEAN
    MaxElapse,  \* how many times time passes far enough to make the file due again
    MaxTicks    \* how many runs of the timed job

Procs == {"task", "tick"}

VARIABLES
    state,    \* row `state`: "unknown" | "healthy" | "suspect" | "unhealthy" | "removed"
    misses,   \* row `misses`: 0..2
    due,      \* row `next_check_at <= now`
    claim,    \* the holder of `claims[file]`: "none" | a process
    pc,       \* [Procs -> "idle" | "queued" | "listed" | "claim" | "read" | "probe" | "write"]
    seen,     \* [Procs -> the row's state, misses and due as `check` read them]
    answer,   \* [Procs -> "none" | "ok" | "gone"]: what the provider said
    elapsed,  \* times that passed
    ticks,    \* runs of the timed job so far
    early     \* a file became unhealthy on a check that read it as not due

vars == <<state, misses, due, claim, pc, seen, answer, elapsed, ticks, early>>

Row == [state: {"unknown", "healthy", "suspect", "unhealthy", "removed"},
        misses: 0..2, due: BOOLEAN]

TypeOK ==
    /\ state \in {"unknown", "healthy", "suspect", "unhealthy", "removed"}
    /\ misses \in 0..2
    /\ due \in BOOLEAN
    /\ claim \in Procs \cup {"none"}
    /\ pc \in [Procs -> {"idle", "queued", "listed", "claim", "read", "probe", "write"}]
    /\ answer \in [Procs -> {"none", "ok", "gone"}]
    /\ early \in BOOLEAN

Init ==
    /\ state = "unknown"
    /\ misses = 0
    /\ due = TRUE            \* `seed`: a `header` import is due now
    /\ claim = "none"
    /\ pc = [p \in Procs |-> "idle"]
    /\ seen = [p \in Procs |-> [state |-> "unknown", misses |-> 0, due |-> TRUE]]
    /\ answer = [p \in Procs |-> "none"]
    /\ elapsed = 0
    /\ ticks = 0
    /\ early = FALSE

(* `queue_first_checks`: `never_checked` finds the file; one task per key. *)
Enqueue ==
    /\ pc["task"] = "idle"
    /\ state = "unknown" /\ due
    /\ pc' = [pc EXCEPT !["task"] = "queued"]
    /\ UNCHANGED <<state, misses, due, claim, seen, answer, elapsed, ticks, early>>

(* The lane starts the task: it calls `check(id)`. *)
TaskStart ==
    /\ pc["task"] = "queued"
    /\ pc' = [pc EXCEPT !["task"] = "claim"]
    /\ UNCHANGED <<state, misses, due, claim, seen, answer, elapsed, ticks, early>>

(* `tick`: `due()` is read once, and the file is in it when it is due now. *)
TickList ==
    /\ pc["tick"] = "idle"
    /\ ticks < MaxTicks
    /\ due
    /\ pc' = [pc EXCEPT !["tick"] = "listed"]
    /\ ticks' = ticks + 1
    /\ UNCHANGED <<state, misses, due, claim, seen, answer, elapsed, early>>

(* The loop reaches the file: `check(id)`, with no look at the row first. *)
TickCheck ==
    /\ pc["tick"] = "listed"
    /\ pc' = [pc EXCEPT !["tick"] = "claim"]
    /\ UNCHANGED <<state, misses, due, claim, seen, answer, elapsed, ticks, early>>

(* `Checking::claim`: taken, or `Busy` and the caller ends. *)
Claim(p) ==
    /\ pc[p] = "claim"
    /\ IF claim = "none"
          THEN /\ claim' = p
               /\ pc' = [pc EXCEPT ![p] = "read"]
          ELSE /\ claim' = claim
               /\ pc' = [pc EXCEPT ![p] = "idle"]
    /\ UNCHANGED <<state, misses, due, seen, answer, elapsed, ticks, early>>

(* `target`: reads the row. A removed file ends the check (`NotFound`). *)
Read(p) ==
    /\ pc[p] = "read"
    /\ seen' = [seen EXCEPT ![p] = [state |-> state, misses |-> misses, due |-> due]]
    /\ IF state = "removed" \/ (Recheck /\ ~due)
          THEN /\ claim' = "none"
               /\ pc' = [pc EXCEPT ![p] = "idle"]
          ELSE /\ claim' = claim
               /\ pc' = [pc EXCEPT ![p] = "probe"]
    /\ UNCHANGED <<state, misses, due, answer, elapsed, ticks, early>>

(* `probe`: the provider says whether the articles are there. A fresh post  *)
(* can be missing at one check and there at the next.                       *)
Probe(p) ==
    /\ pc[p] = "probe"
    /\ \E a \in {"ok", "gone"} : answer' = [answer EXCEPT ![p] = a]
    /\ pc' = [pc EXCEPT ![p] = "write"]
    /\ UNCHANGED <<state, misses, due, claim, seen, elapsed, ticks, early>>

(* The `UPDATE`: the new row follows from what `check` read, not from the  *)
(* row as it is now. `act` runs on the first `unhealthy`.                  *)
Write(p) ==
    /\ pc[p] = "write"
    /\ LET m == seen[p].misses + 1 IN
       IF answer[p] = "ok"
          THEN /\ state' = "healthy"
               /\ misses' = 0
               /\ due' = FALSE
               /\ early' = early
          ELSE IF m >= 2
               THEN /\ state' = "removed"      \* `act`: blocklist, remove the file
                    /\ misses' = 2
                    /\ due' = FALSE
                    /\ early' = (early \/ ~seen[p].due)
               ELSE /\ state' = "suspect"
                    /\ misses' = m
                    /\ due' = FALSE            \* again in 15 minutes
                    /\ early' = early
    /\ claim' = "none"
    /\ pc' = [pc EXCEPT ![p] = "idle"]
    /\ UNCHANGED <<seen, answer, elapsed, ticks>>

(* Time passes: the file's `next_check_at` is reached. *)
Elapse ==
    /\ elapsed < MaxElapse
    /\ ~due
    /\ state \notin {"unknown", "removed"}
    /\ due' = TRUE
    /\ elapsed' = elapsed + 1
    /\ UNCHANGED <<state, misses, claim, pc, seen, answer, ticks, early>>

Next ==
    \/ Enqueue \/ TaskStart \/ TickList \/ TickCheck
    \/ \E p \in Procs : Claim(p) \/ Read(p) \/ Probe(p) \/ Write(p)
    \/ Elapse

Spec == Init /\ [][Next]_vars

(***************************************************************************)
(* Properties                                                              *)
(***************************************************************************)

\* `Checking::claim`: at most one check of the file between claim and release.
OneCheckAtATime ==
    Cardinality({p \in Procs : pc[p] \in {"read", "probe", "write"}}) <= 1

\* A file is removed for missing articles only by a check that read it as due:
\* a first miss is followed by a wait, and the wait is kept.
NoEarlyRemoval == ~early

=============================================================================
