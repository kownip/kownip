-------------------------------- MODULE StreamPool --------------------------------
(* All readers of one on-demand file (direct play, remux, each ffmpeg) go        *)
(* through one pool of engine streams (crates/vodengine/src/storage/stream.rs:   *)
(* Pool, Busy, BlockingReader::{pick,read_on}, spawn_idle_close). The pool      *)
(* mutex guards each step on the slots; a stream's own async mutex lets one read *)
(* use it at a time. The download engine counts a stream as playback while it is *)
(* open, so an open stream nobody reads keeps the downloader busy: the idle      *)
(* timer closes every stream idle for IDLE_CLOSE, the last one too.              *)
(* A read that is a seek also tells the other streams to stop reading ahead      *)
(* (stop_others). Each is told under its own mutex, for an instant and not       *)
(* counted as busy, so no step here changes with it.                             *)
EXTENDS Integers, FiniteSets

CONSTANTS
  Readers,
  Max,       \* POOL_STREAMS
  MaxReads,  \* reads per reader
  MaxIds,    \* streams ever opened
  Bug        \* "none", "openuncounted", "leakbusy", "closebusy", "noturn",
             \* "keeplast"

VARIABLES slots, busy, opening, holder, rd, nextId
vars == <<slots, busy, opening, holder, rd, nextId>>
Ids == 1..MaxIds
Nobody == 0

Init ==
  /\ slots = {1} /\ nextId = 2
  /\ busy = [i \in Ids |-> 0]
  /\ opening = 0
  /\ holder = [i \in Ids |-> Nobody]
  /\ rd = [r \in Readers |-> [pc |-> "idle", s |-> 0, left |-> MaxReads]]

\* pick(): an idle stream near the offset (any idle one, here), else open one,
\* else queue on the least recently used (any one, here). With no stream open
\* and the limit taken by opens under way, it waits for them (no step here).
Pick(r) ==
  LET idle == {i \in slots : busy[i] = 0}
      counted == IF Bug = "openuncounted" THEN 0 ELSE opening
      mayOpen == Cardinality(slots) + counted < Max /\ nextId + opening <= MaxIds
      Take(i) == /\ busy' = [busy EXCEPT ![i] = @ + 1]
                 /\ rd' = [rd EXCEPT ![r].pc = "queued", ![r].s = i, ![r].left = @ - 1]
                 /\ UNCHANGED opening
  IN
  /\ rd[r].pc = "idle" /\ rd[r].left > 0
  /\ \/ \E i \in idle : Take(i)
     \/ /\ mayOpen /\ opening' = opening + 1
        /\ rd' = [rd EXCEPT ![r].pc = "opening"] /\ UNCHANGED busy
     \/ ~mayOpen /\ idle = {} /\ \E i \in slots : Take(i)
  /\ UNCHANGED <<slots, holder, nextId>>

Opened(r) ==
  /\ rd[r].pc = "opening"
  /\ opening' = opening - 1
  /\ slots' = slots \cup {nextId} /\ nextId' = nextId + 1
  /\ busy' = [busy EXCEPT ![nextId] = 1]
  /\ rd' = [rd EXCEPT ![r].pc = "queued", ![r].s = nextId, ![r].left = @ - 1]
  /\ UNCHANGED holder

Locks(r) ==
  /\ rd[r].pc = "queued" /\ holder[rd[r].s] = Nobody
  /\ holder' = [holder EXCEPT ![rd[r].s] = r]
  /\ rd' = [rd EXCEPT ![r].pc = "reading"]
  /\ UNCHANGED <<slots, busy, opening, nextId>>

\* The read ends: bytes, an error, the timeout, or the client's cancel, which
\* may also come while the read still waits for the stream.
Ends(r, cancelled) ==
  LET i == rd[r].s IN
  /\ rd[r].pc = "reading" \/ (cancelled /\ rd[r].pc = "queued")
  /\ holder' = IF holder[i] = r /\ ~(Bug = "noturn" /\ cancelled) THEN [holder EXCEPT ![i] = Nobody] ELSE holder
  /\ busy' = IF Bug = "leakbusy" /\ cancelled THEN busy ELSE [busy EXCEPT ![i] = @ - 1]
  /\ rd' = [rd EXCEPT ![r].pc = "idle", ![r].s = 0]
  /\ UNCHANGED <<slots, opening, nextId>>

\* spawn_idle_close / take_stale: a stream unused for IDLE_CLOSE is closed; the
\* pool has a reopen, so the last one too. Time is not modelled: any idle stream
\* may close, and the timer does close it (fairness below).
CloseIdle(i) ==
  /\ i \in slots
  /\ Bug # "keeplast" \/ Cardinality(slots) > 1
  /\ busy[i] = 0 \/ Bug = "closebusy"
  /\ slots' = slots \ {i}
  /\ UNCHANGED <<busy, opening, holder, rd, nextId>>

Over == (\A r \in Readers : rd[r].pc = "idle" /\ rd[r].left = 0) /\ UNCHANGED vars
Next ==
  \/ \E r \in Readers : Pick(r) \/ Opened(r) \/ Locks(r) \/ Ends(r, TRUE) \/ Ends(r, FALSE)
  \/ \E i \in Ids : CloseIdle(i)
  \/ Over
Spec == Init /\ [][Next]_vars
        /\ \A r \in Readers : /\ WF_vars(Pick(r)) /\ WF_vars(Opened(r))
                              /\ SF_vars(Locks(r)) /\ WF_vars(Ends(r, FALSE))
        /\ \A i \in Ids : WF_vars(CloseIdle(i))

\* One file never uses more than Max provider streams, however many viewers.
AtMostMaxStreams == Cardinality(slots) + opening <= Max
\* A stream counts exactly the reads on it, also after clients leave: a leak
\* would make it look taken for ever.
BusyCountsReads ==
  \A i \in Ids : busy[i] = Cardinality({r \in Readers : rd[r].s = i})
\* No stream is closed under a read.
StreamInUseStaysOpen == \A r \in Readers : rd[r].s # 0 => rd[r].s \in slots
EveryReadEnds == \A r \in Readers : <>(rd[r].pc = "idle" /\ rd[r].left = 0)
\* Once nobody reads, the file holds no stream, though it stays open: the
\* downloader stops counting it as playback and background work goes on.
Done == \A r \in Readers : rd[r].pc = "idle" /\ rd[r].left = 0
IdlePoolLetsGo == Done ~> (slots = {} /\ opening = 0)
=============================================================================
