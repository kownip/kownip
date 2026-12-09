---------------------------- MODULE SegmentCache ----------------------------
(***************************************************************************)
(* The Usenet segment cache (infinidysk-stream, crates/stream/src/cache.rs) *)
(* for one article. Articles do not interact, so one is enough.            *)
(*                                                                         *)
(* Shared state, as in the code:                                           *)
(*   memory   the body is in the memory tier (quick_cache, no lock of ours) *)
(*   entry    the in-flight map's entry for the article (0 = none), read   *)
(*            and written only under the `inflight` mutex                  *)
(*   flights  each fetch: fetching -> inserted -> gone, or fetching -> gone *)
(*            on failure or when every reader dropped it                   *)
(*                                                                         *)
(* A reader (`Cache::body`) checks memory without a lock, then takes the   *)
(* lock and joins the entry or starts a fetch (`Cache::flight`). A fetch   *)
(* inserts the body into memory, then its `Landing` drop takes the lock    *)
(* and removes the entry: two separate steps.                              *)
(*                                                                         *)
(* Fixed = FALSE models the code before the fix; Fixed = TRUE models the   *)
(* fix: the lookup under the lock checks memory again before it starts a   *)
(* fetch.                                                                  *)
(***************************************************************************)
EXTENDS Naturals, FiniteSets

CONSTANTS Readers, Fixed, MaxEvictions

Gens == 1..Cardinality(Readers)   \* each reader starts at most one fetch

VARIABLES
    pc,         \* reader -> "start" | "miss" | "done"
    memory,     \* BOOLEAN
    entry,      \* 0 or the generation of the fetch the map holds
    flights,    \* generation -> "unused" | "fetching" | "inserted" | "gone"
    gen,        \* the last generation handed out
    allowed,    \* a new fetch is legitimate: never fetched, or evicted or
                \* failed since the last good fetch
    double,     \* a fetch started while it was not allowed
    evictions

vars == <<pc, memory, entry, flights, gen, allowed, double, evictions>>

TypeOK ==
    /\ pc \in [Readers -> {"start", "miss", "done"}]
    /\ memory \in BOOLEAN
    /\ entry \in 0..Cardinality(Readers)
    /\ flights \in [Gens -> {"unused", "fetching", "inserted", "gone"}]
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

\* `flight`, all under the inflight mutex: join the entry, or (fix only)
\* take the body another fetch put in memory since Check, or start a fetch.
Lookup(r) ==
    /\ pc[r] = "miss"
    /\ pc' = [pc EXCEPT ![r] = "done"]
    /\ IF entry # 0 \/ (Fixed /\ memory)
         THEN UNCHANGED <<entry, flights, gen, allowed, double>>
         ELSE /\ gen' = gen + 1
                /\ entry' = gen + 1
                /\ flights' = [flights EXCEPT ![gen + 1] = "fetching"]
                /\ double' = (double \/ ~allowed)
                /\ allowed' = FALSE
    /\ UNCHANGED <<memory, evictions>>

\* `direct`: the provider answered and the body goes into memory.
Insert(g) ==
    /\ flights[g] = "fetching"
    /\ flights' = [flights EXCEPT ![g] = "inserted"]
    /\ memory' = TRUE
    /\ UNCHANGED <<pc, entry, gen, allowed, double, evictions>>

\* The `Landing` drop: the entry goes, if it is still this fetch's.
Land(g) ==
    /\ flights[g] = "inserted"
    /\ flights' = [flights EXCEPT ![g] = "gone"]
    /\ entry' = IF entry = g THEN 0 ELSE entry
    /\ UNCHANGED <<pc, memory, gen, allowed, double, evictions>>

\* The fetch failed, or every reader dropped it: nothing is inserted.
Fail(g) ==
    /\ flights[g] = "fetching"
    /\ flights' = [flights EXCEPT ![g] = "gone"]
    /\ entry' = IF entry = g THEN 0 ELSE entry
    /\ allowed' = TRUE
    /\ UNCHANGED <<pc, memory, gen, double, evictions>>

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
    \/ \E g \in Gens : Insert(g) \/ Land(g) \/ Fail(g)
    \/ Evict

Spec == Init /\ [][Next]_vars

\* While the body is live, the article is fetched once: no second fetch
\* unless the body was evicted or the fetch failed.
FetchedOnce == ~double

\* At most one fetch of the article is in flight at a time.
OneInFlight ==
    Cardinality({g \in Gens : flights[g] \in {"fetching", "inserted"}}) <= 1

=============================================================================
