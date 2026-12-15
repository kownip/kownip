---------------------------- MODULE FastStartVerified ----------------------------
(* A viewer gets an article's bytes as they arrive, before its checksum, and     *)
(* FastStart copies them to the on-disk store that later viewers read            *)
(* (crates/usenet/src/reader/mod.rs: Partial, Served, check_served, cancel;      *)
(* crates/download/src/fast_start/{stream,store}.rs). One article of two parts;  *)
(* the first provider's copy is corrupt, the second one's is good.               *)
EXTENDS Integers

CONSTANTS
  MaxOutages, \* fetches that fail outright (an open finding when > 0)
  Bug         \* "none", "nocheck", "abort", "latecheck"

VARIABLES fetch, buf, got, store, poisoned, here
vars == <<fetch, buf, got, store, poisoned, here>>
Parts == {1, 2}

Init ==
  /\ fetch = [state |-> "running", copy |-> "bad", sent |-> 0, outages |-> 0]
  /\ buf = [p \in Parts |-> "none"]     \* Partial::data
  /\ got = [p \in Parts |-> "none"]     \* what the first viewer was served
  /\ store = [p \in Parts |-> "none"]
  /\ poisoned = FALSE
  /\ here = TRUE

\* A retry on another provider resends from the start; `poll` keeps only new parts.
Receive ==
  /\ fetch.state = "running" /\ fetch.sent < 2
  /\ fetch' = [fetch EXCEPT !.sent = @ + 1]
  /\ buf' = [buf EXCEPT ![fetch.sent + 1] = IF @ = "none" THEN fetch.copy ELSE @]
  /\ UNCHANGED <<got, store, poisoned, here>>

\* read_partial, then FastStart::read_engine tees what it got. Once the article
\* was compared (`Served::checked`) the reader gets only the checked article.
Serve(p) ==
  /\ here /\ buf[p] # "none" /\ got[p] = "none"
  /\ fetch.state = "running" \/ (Bug = "latecheck" /\ fetch.state = "done")
  /\ \A q \in Parts : q < p => got[q] # "none"
  /\ got' = [got EXCEPT ![p] = buf[p]]
  /\ store' = IF poisoned THEN store ELSE [store EXCEPT ![p] = buf[p]]
  /\ UNCHANGED <<fetch, buf, poisoned, here>>

Served == \E p \in Parts : got[p] # "none"
ServedBad == \E p \in Parts : got[p] = "bad"
\* Store::poison drops the file and keeps nothing more of it.
Poison == poisoned' = TRUE /\ store' = [p \in Parts |-> "none"]

\* The whole copy is in: the checksum fails and the next provider is asked, or
\* it passes and check_served compares what was served.
Checked ==
  /\ fetch.state = "running" /\ fetch.sent = 2
  /\ IF fetch.copy = "bad" THEN
       /\ fetch' = [fetch EXCEPT !.copy = "good", !.sent = 0]
       /\ UNCHANGED <<store, poisoned>>
     ELSE
       /\ fetch' = [fetch EXCEPT !.state = "done"]
       /\ IF ServedBad /\ Bug # "nocheck" THEN Poison ELSE UNCHANGED <<store, poisoned>>
  /\ UNCHANGED <<buf, got, here>>

\* The fetch fails without a checked article; the viewer gets the error.
Outage ==
  /\ fetch.state = "running" /\ fetch.outages < MaxOutages
  /\ fetch' = [fetch EXCEPT !.state = "failed", !.outages = @ + 1]
  /\ UNCHANGED <<buf, got, store, poisoned, here>>

\* cancel(): a fetch that served bytes finishes in the background.
Leaves ==
  /\ here /\ here' = FALSE
  /\ fetch' = IF fetch.state = "running" /\ (~Served \/ Bug = "abort")
              THEN [fetch EXCEPT !.state = "aborted"] ELSE fetch
  /\ UNCHANGED <<buf, got, store, poisoned>>

Over == fetch.state # "running" /\ UNCHANGED vars
Next == Receive \/ Checked \/ Outage \/ Leaves \/ Over \/ \E p \in Parts : Serve(p)
Spec == Init /\ [][Next]_vars /\ WF_vars(Receive) /\ WF_vars(Checked)

\* In the end later viewers read only checked bytes.
StoreEndsClean == <>[](\A p \in Parts : store[p] # "bad")
=============================================================================
