------------------------------- MODULE EncoderPin -------------------------------
(* Which encoder serves the viewers of one fMP4 stream: the pin, the streams    *)
(* it names, a hardware failure and the reaper (Manager::{pin,downgrade,reap}   *)
(* in crates/vod/src/transcode/session.rs). A player keeps the init segment it  *)
(* loaded first, and segments of another encoder do not decode under it.        *)
EXTENDS Integers, FiniteSets

CONSTANTS
  Viewers,
  Bug,        \* "none", or "reapany": the reaper drops the pin with any stream
  AllowIdle,  \* viewers pause longer than idle_timeout (an open finding)
  LateFail    \* hardware fails after its init was handed out (an open finding)

VARIABLES pin, stream, failed, hwWorks, viewer
vars == <<pin, stream, failed, hwWorks, viewer>>
Encoders == {"hw", "sw"}

Init ==
  /\ pin = "none"
  /\ stream = [e \in Encoders |-> "none"]   \* "none", "open" (no segment yet), "served"
  /\ failed = [e \in Encoders |-> FALSE]    \* a failure memo is still live
  /\ hwWorks \in BOOLEAN
  /\ viewer = [v \in Viewers |-> [init |-> "none", seg |-> "none", idle |-> FALSE]]

\* pin(): the pinned encoder, or the policy's choice now. The choice may differ
\* from the last one: max_sessions, a degraded backend, a new hardware report.
Choices == IF pin = "none" THEN Encoders ELSE {pin}
Works(e) == e = "sw" \/ hwWorks
Serve(v, e, s) == viewer' = [viewer EXCEPT ![v] = [init |-> IF @.init = "none" THEN e ELSE @.init,
                                                  seg |-> s, idle |-> FALSE]]

\* Manager::init, with the downgrade when hardware fails before it.
GetInit(v) ==
  /\ viewer[v].init = "none"
  /\ \E e \in Choices :
       IF Works(e) THEN
         /\ pin' = e
         /\ stream' = [stream EXCEPT ![e] = IF @ = "none" THEN "open" ELSE @]
         /\ Serve(v, e, "none") /\ UNCHANGED failed
       ELSE \* downgrade: hardware failed before it served a segment
         /\ stream["hw"] # "served"
         /\ pin' = "sw" /\ failed' = [failed EXCEPT !["hw"] = TRUE]
         /\ stream' = [hw |-> "open", sw |-> IF stream["sw"] = "none" THEN "open" ELSE stream["sw"]]
         /\ Serve(v, "sw", "none")
  /\ UNCHANGED hwWorks

GetSegment(v) ==
  /\ viewer[v].init # "none"
  /\ \E e \in Choices :
       IF Works(e) THEN
         /\ pin' = e /\ stream' = [stream EXCEPT ![e] = "served"]
         /\ Serve(v, e, e) /\ UNCHANGED failed
       ELSE
         /\ stream["hw"] # "served"
         /\ pin' = "sw" /\ failed' = [failed EXCEPT !["hw"] = TRUE]
         /\ stream' = [hw |-> "open", sw |-> "served"]
         /\ Serve(v, "sw", "sw")
  /\ UNCHANGED hwWorks

\* `downgrade` looks only at served segments, so a failure between the init and
\* the first segment moves a viewer that holds the hardware init to software.
InitOnly == stream["hw"] = "open" /\ \E v \in Viewers : viewer[v].init = "hw"
HardwareChanges ==
  /\ LateFail \/ ~InitOnly
  /\ hwWorks' = ~hwWorks /\ UNCHANGED <<pin, stream, failed, viewer>>
MemoExpires == failed' = [e \in Encoders |-> FALSE] /\ UNCHANGED <<pin, stream, hwWorks, viewer>>
Pauses(v) ==
  /\ AllowIdle /\ viewer[v].init # "none"
  /\ viewer' = [viewer EXCEPT ![v].idle = TRUE]
  /\ UNCHANGED <<pin, stream, failed, hwWorks>>

\* The encoder whose runs a viewer keeps alive: the one that answers it now.
Uses(v) == IF viewer[v].seg # "none" THEN viewer[v].seg ELSE viewer[v].init
InUse(e) == \E v \in Viewers : Uses(v) = e /\ ~viewer[v].idle

Reap(e) ==
  /\ stream[e] # "none" /\ ~InUse(e) /\ ~failed[e]
  /\ stream' = [stream EXCEPT ![e] = "none"]
  /\ pin' = IF pin = e \/ Bug = "reapany" THEN "none" ELSE pin
  /\ UNCHANGED <<failed, hwWorks, viewer>>

Next ==
  \/ \E v \in Viewers : GetInit(v) \/ GetSegment(v) \/ Pauses(v)
  \/ \E e \in Encoders : Reap(e)
  \/ HardwareChanges \/ MemoExpires
Spec == Init /\ [][Next]_vars

\* Every segment a viewer gets comes from the encoder of its init segment.
SegmentsMatchInit == \A v \in Viewers : viewer[v].seg \in {"none", viewer[v].init}
=============================================================================
