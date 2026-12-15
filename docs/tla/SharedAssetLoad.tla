----------------------------- MODULE SharedAssetLoad -----------------------------
(* The first requests for one file share one open and one parse, whatever the    *)
(* delivery (crates/vod/src/httpx/engine.rs: Flight, Lead, Waiter,              *)
(* Engine::flight). One action is one hold of a flight lock.                    *)
EXTENDS Integers, FiniteSets

CONSTANTS
  Requests,
  MaxFlights,
  MaxErrors,
  Bug   \* "none", "leaderctx", "nosingle", "nopublish"

VARIABLES map, flight, req, cached, errors
vars == <<map, flight, req, cached, errors>>
Flights == 1..MaxFlights

Init ==
  /\ map = 0
  /\ flight = [f \in Flights |-> [state |-> "free", waiters |-> {}, abandoned |-> FALSE,
                                  cancelled |-> FALSE, res |-> "none"]]
  /\ req = [q \in Requests |-> [pc |-> "start", f |-> 0, gone |-> FALSE, res |-> "none"]]
  /\ cached = FALSE
  /\ errors = 0

Free == {f \in Flights : flight[f].state = "free"}
End(q, res) == req' = [req EXCEPT ![q].pc = "done", ![q].res = res]

Enter(q) ==
  /\ req[q].pc = "start"
  /\ IF cached THEN End(q, "ok") /\ UNCHANGED <<map, flight>>
     ELSE IF req[q].gone THEN End(q, "cancelled") /\ UNCHANGED <<map, flight>>
     ELSE IF map # 0 /\ ~flight[map].abandoned /\ Bug # "nosingle" THEN
       /\ flight' = [flight EXCEPT ![map].waiters = @ \cup {q}]
       /\ req' = [req EXCEPT ![q].pc = "follow", ![q].f = map]
       /\ UNCHANGED map
     ELSE
       /\ Free # {}
       /\ LET f == CHOOSE x \in Free : \A y \in Free : x <= y IN
            /\ map' = f
            /\ flight' = [flight EXCEPT ![f].state = "loading", ![f].waiters = {q}]
            /\ req' = [req EXCEPT ![q].pc = "lead", ![q].f = f]
  /\ UNCHANGED <<cached, errors>>

\* The client goes away: Waiter::leave, run by the cancelling thread.
ClientLeaves(q) ==
  /\ ~req[q].gone /\ req[q].pc \in {"lead", "follow"}
  /\ req' = [req EXCEPT ![q].gone = TRUE]
  /\ LET f == req[q].f  left == flight[f].waiters \ {q} IN
       flight' = IF flight[f].res # "none" THEN flight
                 ELSE [flight EXCEPT ![f].waiters = left,
                        ![f].abandoned = @ \/ left = {},
                        ![f].cancelled = @ \/ (Bug = "leaderctx" /\ req[q].pc = "lead")]
  /\ UNCHANGED <<map, cached, errors>>

\* The last waiter cancels the load after it dropped the flight lock.
CancelLoad(f) ==
  /\ flight[f].abandoned /\ ~flight[f].cancelled
  /\ flight' = [flight EXCEPT ![f].cancelled = TRUE]
  /\ UNCHANGED <<map, req, cached, errors>>

\* The load ends on the leader's thread (Lead::publish, also after a panic).
LoadEnds(f) ==
  /\ flight[f].state = "loading"
  /\ \E res \in {"ok", "error", "cancelled"} :
       /\ res = "cancelled" => flight[f].cancelled
       /\ res = "error" => errors < MaxErrors
       /\ errors' = IF res = "error" THEN errors + 1 ELSE errors
       /\ cached' = (cached \/ res = "ok")
       /\ IF Bug = "nopublish" /\ res = "error"
          THEN flight' = [flight EXCEPT ![f].state = "over"] /\ UNCHANGED map
          ELSE /\ flight' = [flight EXCEPT ![f].state = "over", ![f].res = res]
               /\ map' = IF map = f THEN 0 ELSE map
  /\ UNCHANGED req

Result(q) ==
  LET f == req[q].f IN
  /\ req[q].pc \in {"lead", "follow"}
  /\ \/ /\ flight[f].res # "none"
        /\ IF flight[f].res # "ok" /\ flight[f].abandoned /\ ~req[q].gone
           THEN req' = [req EXCEPT ![q].pc = "start", ![q].f = 0]
           ELSE End(q, flight[f].res)
     \/ /\ req[q].pc = "follow" /\ req[q].gone /\ flight[f].res = "none"
        /\ End(q, "cancelled")
  /\ UNCHANGED <<map, flight, cached, errors>>

Over == (\A q \in Requests : req[q].pc = "done") /\ UNCHANGED vars
Next ==
  \/ \E q \in Requests : Enter(q) \/ ClientLeaves(q) \/ Result(q)
  \/ \E f \in Flights : CancelLoad(f) \/ LoadEnds(f)
  \/ Over
Spec == Init /\ [][Next]_vars
        /\ \A q \in Requests : WF_vars(Enter(q)) /\ WF_vars(Result(q))
        /\ \A f \in Flights : WF_vars(LoadEnds(f))

\* A client that is still there never gets the error of one that left.
LiveClientNeverCancelled ==
  \A q \in Requests : req[q].res = "cancelled" => req[q].gone
\* One load of the file runs for the clients that wait for it.
OneLoadAtATime ==
  Cardinality({f \in Flights : flight[f].state = "loading" /\ ~flight[f].abandoned}) <= 1
EveryRequestEnds == \A q \in Requests : <>(req[q].pc = "done")
=============================================================================
