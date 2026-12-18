---------------------------- MODULE SegmentCache ----------------------------
(***************************************************************************)
(* The Usenet segment cache (infinidysk-stream, crates/stream/src/cache.rs) *)
(* for one article. Articles do not interact, so one is enough.            *)
(*                                                                         *)
(* Shared state, as in the code:                                           *)
(*   memory   the body is in the memory tier (its own lock, not inflight) *)
(*   entry    the in-flight map's entry for the article (0 = none), read   *)
(*            and written only under the `inflight` mutex                  *)
(*   flights  each fetch: queued -> sent -> inserted -> gone; sent -> gone *)
(*            on failure; queued -> gone when every reader dropped it      *)
(*                                                                         *)
(* A reader (`Cache::body`) checks memory without a lock, then takes the   *)
(* lock and joins the entry or starts a fetch (`Cache::start`).  The fetch *)
(* asks the provider once its request is on a connection (`Send`, the      *)
(* request's `Stage::Pipeline`). It inserts the body into memory, then its *)
(* `Landing` drop takes the lock and removes the entry: two separate steps. *)
(*                                                                         *)
(* Fixed = FALSE models the code before the fix; Fixed = TRUE models the   *)
(* fix: the lookup under the lock checks memory again before it starts a   *)
(* fetch.                                                                  *)
(*                                                                         *)
(* KeepSent = TRUE models the readers' cancel (`SegmentReader::cancel` in  *)
(* reader/mod.rs): a reader lets go of a fetch only before its request is  *)
(* on a connection; one already sent finishes and lands. KeepSent = FALSE  *)
(* is the code before U21: the readers dropped a sent fetch too, its entry *)
(* went, and the connection read the reply anyway (`Drain`: the body sink  *)
(* put it in memory later), so a reader that came meanwhile asked again.   *)
(* The model takes a reader's check of the stage and its abort as one step *)
(* with the request's move onto a connection; in the code a task running   *)
(* on another thread at that moment can still hand its request over.       *)
(***************************************************************************)
EXTENDS Naturals, FiniteSets

CONSTANTS Readers, Fixed, KeepSent, MaxEvictions

Gens == 1..Cardinality(Readers)   \* each reader starts at most one fetch

VARIABLES
    pc,         \* reader -> "start" | "miss" | "done"
    memory,     \* BOOLEAN
    entry,      \* 0 or the generation of the fetch the map holds
    flights,    \* generation -> "unused" | "queued" | "sent" | "draining"
                \*   | "inserted" | "gone"
    gen,        \* the last generation handed out
    allowed,    \* a new fetch is legitimate: never fetched, or evicted or
                \* failed since the last good fetch
    double,     \* the provider was asked while it was not allowed
    evictions

vars == <<pc, memory, entry, flights, gen, allowed, double, evictions>>

TypeOK ==
    /\ pc \in [Readers -> {"start", "miss", "done"}]
    /\ memory \in BOOLEAN
    /\ entry \in 0..Cardinality(Readers)
    /\ flights \in [Gens -> {"unused", "queued", "sent", "draining", "inserted", "gone"}]
    /\ gen \in 0..Cardinality(Readers)
    /\ allowed \in BOOLEAN
    /\ double \in BOOLEAN
    /\ evictions \in 0..MaxEvictions

Init ==
    /\ pc = [r \in Readers |-> "start"]
    /\ memory = FALSE
    /\ entry = 0
    /\ flights = [g \in Gens |-> "unused"]
    /\ gen = 0
    /\ allowed = TRUE
    /\ double = FALSE
    /\ evictions = 0

\* `body`: the lock-free memory check.
Check(r) ==
    /\ pc[r] = "start"
    /\ pc' = [pc EXCEPT ![r] = IF memory THEN "done" ELSE "miss"]
    /\ UNCHANGED <<memory, entry, flights, gen, allowed, double, evictions>>

\* `start`, all under the inflight mutex: join the entry, or (fix only)
\* take the body another fetch put in memory since Check, or start a fetch.
Lookup(r) ==
    /\ pc[r] = "miss"
    /\ pc' = [pc EXCEPT ![r] = "done"]
    /\ IF entry # 0 \/ (Fixed /\ memory)
         THEN UNCHANGED <<entry, flights, gen, allowed, double>>
         ELSE /\ gen' = gen + 1
                /\ entry' = gen + 1
                /\ flights' = [flights EXCEPT ![gen + 1] = "queued"]
                /\ UNCHANGED <<allowed, double>>
    /\ UNCHANGED <<memory, evictions>>

\* The request goes onto a provider connection: the provider is asked.
Send(g) ==
    /\ flights[g] = "queued"
    /\ flights' = [flights EXCEPT ![g] = "sent"]
    /\ double' = (double \/ ~allowed)
    /\ allowed' = FALSE
    /\ UNCHANGED <<pc, memory, entry, gen, evictions>>

\* The provider answered and the body goes into memory. Between the two the fetch
\* is still "sent": readers that leave do not drop it (`asked` in the reader counts
\* `Stage::Done`).
Insert(g) ==
    /\ flights[g] = "sent"
    /\ flights' = [flights EXCEPT ![g] = "inserted"]
    /\ memory' = TRUE
    /\ UNCHANGED <<pc, entry, gen, allowed, double, evictions>>

\* The `Landing` drop: the entry goes, if it is still this fetch's.
Land(g) ==
    /\ flights[g] = "inserted"
    /\ flights' = [flights EXCEPT ![g] = "gone"]
    /\ entry' = IF entry = g THEN 0 ELSE entry
    /\ UNCHANGED <<pc, memory, gen, allowed, double, evictions>>

\* The provider failed: nothing is inserted.
Fail(g) ==
    /\ flights[g] = "sent"
    /\ flights' = [flights EXCEPT ![g] = "gone"]
    /\ entry' = IF entry = g THEN 0 ELSE entry
    /\ allowed' = TRUE
    /\ UNCHANGED <<pc, memory, gen, double, evictions>>

\* Every reader dropped the fetch: one not yet sent goes without asking the
\* provider; before U21 a sent one went too, its reply still on the way.
Drop(g) ==
    \/ /\ flights[g] = "queued"
       /\ flights' = [flights EXCEPT ![g] = "gone"]
       /\ entry' = IF entry = g THEN 0 ELSE entry
       /\ UNCHANGED <<pc, memory, gen, allowed, double, evictions>>
    \/ /\ ~KeepSent
       /\ flights[g] = "sent"
       /\ flights' = [flights EXCEPT ![g] = "draining"]
       /\ entry' = IF entry = g THEN 0 ELSE entry
       /\ UNCHANGED <<pc, memory, gen, allowed, double, evictions>>

\* The connection read the dropped fetch's reply; the body sink kept it.
Drain(g) ==
    /\ flights[g] = "draining"
    /\ flights' = [flights EXCEPT ![g] = "gone"]
    /\ memory' = TRUE
    /\ UNCHANGED <<pc, entry, gen, allowed, double, evictions>>

\* The memory bound evicts the body (a disable's clear is the same step).
Evict ==
    /\ memory
    /\ evictions < MaxEvictions
    /\ memory' = FALSE
    /\ allowed' = TRUE
    /\ evictions' = evictions + 1
    /\ UNCHANGED <<pc, entry, flights, gen, double>>

Next ==
    \/ \E r \in Readers : Check(r) \/ Lookup(r)
    \/ \E g \in Gens : Send(g) \/ Insert(g) \/ Land(g) \/ Fail(g) \/ Drop(g) \/ Drain(g)
    \/ Evict

Spec == Init /\ [][Next]_vars

\* While the body is live, the provider is asked for the article once: no
\* second request unless the body was evicted or the provider failed.
FetchedOnce == ~double

\* At most one fetch of the article is in flight at a time.
OneInFlight ==
    Cardinality({g \in Gens : flights[g] \in {"queued", "sent", "draining", "inserted"}}) <= 1

=============================================================================
