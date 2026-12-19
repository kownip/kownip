------------------- MODULE WatchPartyNativeControls ---------------------
(***************************************************************************)
(* One member's player in a Watch Party room while its video is in        *)
(* Safari's own full-screen player (iPhone, `webkitEnterFullscreen`).     *)
(* There the person has only Apple's controls, which reach the page only  *)
(* as media events (pause, play, seeking).                                 *)
(*                                                                         *)
(* Promise: the person's pause, play and seeks there become room           *)
(* commands; the system's pauses (Done, which closes the player; the lock  *)
(* screen or a call, which hide the page; a frozen page; the end of the    *)
(* media; a new source) and the driver's own pause, play and seeks never   *)
(* do.                                                                     *)
(*                                                                         *)
(* Models kow/apps/app/src/watch-party/driver.ts: `mark`, `unmark`,     *)
(* `takeMark`, `pause`, `play` (a mark only for a call that fires an       *)
(* event), `handleEvent` (`pause`/`play`/`seeking`, `webkitendfullscreen`, *)
(* `emptied`), `foreign`, `personCanCommand`, `settleAct`, `dropAct`,      *)
(* `wake` (a hidden page drops the act), `runStep` (no step during a hold  *)
(* or an act), `nativeFullscreen` in driverSupport.ts.                     *)
(*                                                                         *)
(* Time is abstract. Assumptions:                                          *)
(*  - The settle (PERSON_SETTLE, PERSON_SEEK_WAIT) outlasts the dispatch   *)
(*    of events fired together: Done's pause and webkitendfullscreen, the  *)
(*    lock's pause and visibilitychange. So `Settle` waits for an empty    *)
(*    event queue.                                                         *)
(*  - A system pause with the page visible and not closing the player     *)
(*    comes with a frozen page (the phone slept): its settle is late       *)
(*    (PERSON_FROZEN) and drops the act. A system pause with the page      *)
(*    visible and awake (an interruption banner) cannot be told from the   *)
(*    person's and is not modelled.                                        *)
(*  - The element queues the event of a change at once, and the driver    *)
(*    steps on timers 500 ms apart: the driver does not step between a     *)
(*    change of the person or the system and its event. (An own call made *)
(*    while such an event waits fires an event of the same kind after it, *)
(*    and the first takes the mark: TLC finds this when `DriverCanStep`    *)
(*    drops the guard.)                                                    *)
(*  - An own event comes within EXPECT_MS of its call: marks do not        *)
(*    expire. A refused play() fires nothing and unmarks: net no change,   *)
(*    not modelled.                                                        *)
(* The pessimistic order: the driver reads the full-screen and visibility  *)
(* state as of the events it has handled (`fsView`, `visView`), not the    *)
(* truth, so a pause handled before the end of full screen or the hide     *)
(* event starts an act.                                                    *)
(***************************************************************************)
EXTENDS Naturals, Sequences

MaxSteps == 9
MaxQueue == 3

Kinds == {"pause", "play", "seeking"}
Pseudo == {"end", "hidden", "visible", "emptied"}
Origins == {"driver", "person", "system"}
NoAct == [on |-> FALSE, playState |-> FALSE, seek |-> FALSE, playOrigin |-> "none", seekOrigin |-> "none", late |-> FALSE]

VARIABLES
    fs,           \* the element is in Safari's own player
    fsView,       \* el.webkitDisplayingFullscreen as of the events the driver handled
    vis,          \* the page is visible
    visView,      \* document.visibilityState as of the events the driver handled
    paused,       \* el.paused
    ended,        \* el.ended
    roomPlays,    \* the room plays (playing, or waiting to resume), as this client knows it
    control,      \* canControl()
    others,       \* othersWatching()
    queue,        \* media events fired and not handled yet, in order: [k, o]
    marks,        \* [Kinds -> 0..MaxQueue]: own events still to come
    act,          \* the person's change that has not settled (PersonAct)
    hold,         \* holdUntil is in the future
    inFlight,     \* "none" | "pause" | "play": the last play-state command, not answered
    frozen,       \* the page sleeps: a settle now is late
    waitAnswer,   \* a pause was sent and neither its answer nor the end of the hold (HOLD_MS) came
    ownAsForeign, \* BAD: an event of the driver's call was taken as someone else's
    foreignAsOwn, \* BAD: an event of the person or the system took a driver's mark
    sysCommand,   \* BAD: a command came from an event that was not the person's
    noControl,    \* BAD: a command from a member that may not control
    undone,       \* BAD: the driver changed the element during an act, or undid a sent pause before the answer
    steps

vars == <<fs, fsView, vis, visView, paused, ended, roomPlays, control, others, queue, marks, act, hold,
          inFlight, frozen, waitAnswer, ownAsForeign, foreignAsOwn, sysCommand, noControl, undone, steps>>
bad == <<ownAsForeign, foreignAsOwn, sysCommand, noControl, undone>>
badButUndone == <<ownAsForeign, foreignAsOwn, sysCommand, noControl>>

Ev(k, o) == [k |-> k, o |-> o]
Room == Len(queue) < MaxQueue
Room2 == Len(queue) + 1 < MaxQueue

Init ==
    /\ fs = TRUE /\ fsView = TRUE
    /\ vis = TRUE /\ visView = TRUE
    /\ paused \in BOOLEAN
    /\ ended = FALSE
    /\ roomPlays = ~paused
    /\ control \in BOOLEAN
    /\ others \in BOOLEAN
    /\ queue = <<>>
    /\ marks = [k \in Kinds |-> 0]
    /\ act = NoAct
    /\ hold = FALSE
    /\ inFlight = "none"
    /\ frozen = FALSE
    /\ waitAnswer = FALSE
    /\ ownAsForeign = FALSE /\ foreignAsOwn = FALSE /\ sysCommand = FALSE /\ noControl = FALSE /\ undone = FALSE
    /\ steps = 0

\* ---- The driver's own calls (Driver.pause, Driver.play, Driver.seekTo): runStep corrects the element. ----

DriverCanStep == ~hold /\ ~act.on /\ \A i \in 1..Len(queue) : queue[i].o = "driver"

DriverPlay ==
    /\ DriverCanStep /\ roomPlays /\ paused /\ Room
    /\ marks' = [marks EXCEPT !["play"] = @ + 1]
    /\ paused' = FALSE /\ ended' = FALSE
    /\ queue' = Append(queue, Ev("play", "driver"))
    /\ UNCHANGED <<fs, fsView, vis, visView, roomPlays, control, others, act, hold, inFlight, frozen, waitAnswer, badButUndone>>

DriverPause ==
    /\ DriverCanStep /\ ~roomPlays /\ Room
    \* pause() of a paused element fires nothing, so it marks nothing.
    /\ IF paused
       THEN UNCHANGED <<marks, queue, paused>>
       ELSE /\ marks' = [marks EXCEPT !["pause"] = @ + 1]
            /\ paused' = TRUE
            /\ queue' = Append(queue, Ev("pause", "driver"))
    /\ UNCHANGED <<fs, fsView, vis, visView, ended, roomPlays, control, others, act, hold, inFlight, frozen, waitAnswer, badButUndone>>

\* A landing, or the move to the room's position: setting currentTime always fires seeking.
DriverSeek ==
    /\ DriverCanStep /\ Room
    /\ marks' = [marks EXCEPT !["seeking"] = @ + 1]
    /\ ended' = FALSE
    /\ queue' = Append(queue, Ev("seeking", "driver"))
    /\ UNCHANGED <<fs, fsView, vis, visView, paused, roomPlays, control, others, act, hold, inFlight, frozen, waitAnswer, badButUndone>>

\* ---- The person, with Apple's controls (only while the player shows and the page is visible). ----
\* A tap comes after the events of the system and the driver before it are dispatched; the person's own taps and a
\* scrub can queue together.
PersonTurn == \A i \in 1..Len(queue) : queue[i].o = "person"

PersonPause ==
    /\ fs /\ vis /\ PersonTurn /\ ~paused /\ Room
    /\ paused' = TRUE
    /\ queue' = Append(queue, Ev("pause", "person"))
    /\ UNCHANGED <<fs, fsView, vis, visView, ended, roomPlays, control, others, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

PersonPlay ==
    /\ fs /\ vis /\ PersonTurn /\ paused /\ Room
    /\ paused' = FALSE /\ ended' = FALSE
    /\ queue' = Append(queue, Ev("play", "person"))
    /\ UNCHANGED <<fs, fsView, vis, visView, roomPlays, control, others, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

PersonSeek ==
    /\ fs /\ vis /\ PersonTurn /\ Room
    /\ ended' = FALSE
    /\ queue' = Append(queue, Ev("seeking", "person"))
    /\ UNCHANGED <<fs, fsView, vis, visView, paused, roomPlays, control, others, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

\* ---- The system. ----

\* Done: Safari pauses the element and closes its player, in either order.
Done ==
    /\ fs /\ Room2
    /\ fs' = FALSE
    /\ IF paused
       THEN queue' = Append(queue, Ev("end", "system"))
       ELSE \E first \in BOOLEAN :
              queue' = IF first THEN queue \o <<Ev("pause", "system"), Ev("end", "system")>>
                                ELSE queue \o <<Ev("end", "system"), Ev("pause", "system")>>
    /\ paused' = TRUE
    /\ UNCHANGED <<fsView, vis, visView, ended, roomPlays, control, others, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

\* The lock screen, a call or another app: the page hides and the system pauses the element, in either order.
Hide ==
    /\ vis /\ ~paused /\ Room2
    /\ vis' = FALSE
    /\ \E first \in BOOLEAN :
         queue' = IF first THEN queue \o <<Ev("pause", "system"), Ev("hidden", "system")>>
                           ELSE queue \o <<Ev("hidden", "system"), Ev("pause", "system")>>
    /\ paused' = TRUE
    /\ UNCHANGED <<fs, fsView, visView, ended, roomPlays, control, others, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

\* Coming back (unlock, the end of a call) and a tap on the page's full-screen button take far longer than the
\* dispatch of the events before them.
Show ==
    /\ ~vis /\ queue = <<>>
    /\ vis' = TRUE
    /\ queue' = Append(queue, Ev("visible", "system"))
    /\ UNCHANGED <<fs, fsView, visView, paused, ended, roomPlays, control, others, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

\* The phone sleeps with the page still visible: the system pauses it, and the settle runs late.
Sleep ==
    /\ vis /\ ~paused /\ Room
    /\ paused' = TRUE /\ frozen' = TRUE
    /\ queue' = Append(queue, Ev("pause", "system"))
    /\ UNCHANGED <<fs, fsView, vis, visView, ended, roomPlays, control, others, marks, act, hold, inFlight, waitAnswer, bad>>

MediaEnds ==
    /\ ~paused /\ Room
    /\ paused' = TRUE /\ ended' = TRUE
    /\ queue' = Append(queue, Ev("pause", "system"))
    /\ UNCHANGED <<fs, fsView, vis, visView, roomPlays, control, others, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

\* The player loads another source on the element (the next title, a quality change): it pauses it, then empties it.
NewSource ==
    /\ Room2
    /\ queue' = IF paused THEN Append(queue, Ev("emptied", "system"))
                ELSE queue \o <<Ev("pause", "system"), Ev("emptied", "system")>>
    /\ paused' = TRUE
    /\ UNCHANGED <<fs, fsView, vis, visView, ended, roomPlays, control, others, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

EnterPlayer ==
    /\ ~fs /\ vis /\ queue = <<>>
    /\ fs' = TRUE /\ fsView' = TRUE
    /\ UNCHANGED <<vis, visView, paused, ended, roomPlays, control, others, queue, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

\* ---- The driver handles the next event (Driver.handleEvent). ----

PersonCanCommand(fsV, visV) == fsV /\ visV /\ ~ended /\ control

Dispatch ==
    /\ queue # <<>>
    /\ LET e == Head(queue) IN
       /\ queue' = Tail(queue)
       /\ IF e.k \in Kinds
          THEN LET own == marks[e.k] > 0 IN
               /\ marks' = IF own THEN [marks EXCEPT ![e.k] = @ - 1] ELSE marks
               /\ ownAsForeign' = (ownAsForeign \/ (e.o = "driver" /\ ~own))
               /\ foreignAsOwn' = (foreignAsOwn \/ (e.o # "driver" /\ own))
               /\ act' = IF ~own /\ PersonCanCommand(fsView, visView)
                         THEN [act EXCEPT !.on = TRUE,
                                          !.playState = (@ \/ e.k # "seeking"),
                                          !.seek = (@ \/ e.k = "seeking"),
                                          !.playOrigin = IF e.k # "seeking" THEN e.o ELSE @,
                                          !.seekOrigin = IF e.k = "seeking" THEN e.o ELSE @,
                                          !.late = (@ \/ frozen)]
                         ELSE act
               /\ UNCHANGED <<fsView, visView>>
          ELSE /\ fsView' = IF e.k = "end" THEN FALSE ELSE fsView
               /\ visView' = IF e.k = "hidden" THEN FALSE ELSE IF e.k = "visible" THEN TRUE ELSE visView
               \* webkitendfullscreen, a hidden page (wake) and a new source drop the act.
               /\ act' = IF e.k \in {"end", "hidden", "emptied"} THEN NoAct ELSE act
               /\ UNCHANGED <<marks, ownAsForeign, foreignAsOwn>>
    /\ UNCHANGED <<fs, vis, paused, ended, roomPlays, control, others, hold, inFlight, frozen, waitAnswer,
                   sysCommand, noControl, undone>>

\* ---- The act settles (Driver.settleAct). ----

Settle ==
    /\ act.on /\ queue = <<>>
    /\ act' = NoAct
    /\ frozen' = FALSE
    /\ IF ~act.late /\ PersonCanCommand(fsView, visView)
       THEN LET pauseCmd == act.playState /\ paused /\ roomPlays
                playCmd == act.playState /\ ~paused /\ ~roomPlays
            IN /\ inFlight' = IF pauseCmd THEN "pause" ELSE IF playCmd THEN "play" ELSE inFlight
               /\ hold' = (hold \/ pauseCmd \/ act.seek \/ (playCmd /\ ~others))
               /\ waitAnswer' = (waitAnswer \/ pauseCmd)
               /\ sysCommand' = (sysCommand \/ ((pauseCmd \/ playCmd) /\ act.playOrigin # "person")
                                            \/ (act.seek /\ act.seekOrigin # "person"))
               /\ noControl' = (noControl \/ ((pauseCmd \/ playCmd \/ act.seek) /\ ~control))
       ELSE UNCHANGED <<inFlight, hold, waitAnswer, sysCommand, noControl>>
    /\ UNCHANGED <<fs, fsView, vis, visView, paused, ended, roomPlays, control, others, queue, marks,
                   ownAsForeign, foreignAsOwn, undone>>

\* ---- moss. ----

\* The answer to this member's command: a new rev not by another member ends the hold.
Answer ==
    /\ inFlight # "none"
    /\ roomPlays' = (inFlight = "play")
    /\ inFlight' = "none"
    /\ hold' = FALSE
    /\ waitAnswer' = FALSE
    /\ UNCHANGED <<fs, fsView, vis, visView, paused, ended, control, others, queue, marks, act, frozen, bad>>

\* No answer in HOLD_MS: the driver steps again.
HoldEnds ==
    /\ hold
    /\ hold' = FALSE
    /\ waitAnswer' = FALSE
    /\ UNCHANGED <<fs, fsView, vis, visView, paused, ended, roomPlays, control, others, queue, marks, act, inFlight, frozen, bad>>

\* Another member plays or pauses the room.
OtherCommand ==
    /\ roomPlays' = ~roomPlays
    /\ UNCHANGED <<fs, fsView, vis, visView, paused, ended, control, others, queue, marks, act, hold, inFlight, frozen, waitAnswer, bad>>

\* A guard on the driver's element changes: during an act, and while a sent pause waits for its answer.
Guarded(A) ==
    /\ A
    /\ undone' = (undone \/ act.on \/ (waitAnswer /\ ~paused'))

Step(A) == steps < MaxSteps /\ steps' = steps + 1 /\ A

Next ==
    \/ Step(Guarded(DriverPlay)) \/ Step(Guarded(DriverPause)) \/ Step(Guarded(DriverSeek))
    \/ Step(PersonPause) \/ Step(PersonPlay) \/ Step(PersonSeek)
    \/ Step(Done) \/ Step(Hide) \/ Step(Show) \/ Step(Sleep) \/ Step(MediaEnds) \/ Step(NewSource) \/ Step(EnterPlayer)
    \/ Step(Dispatch) \/ Step(Settle)
    \/ Step(Answer) \/ Step(HoldEnds) \/ Step(OtherCommand)
    \/ (steps = MaxSteps /\ UNCHANGED vars)

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ fs \in BOOLEAN /\ fsView \in BOOLEAN /\ vis \in BOOLEAN /\ visView \in BOOLEAN
    /\ paused \in BOOLEAN /\ ended \in BOOLEAN /\ roomPlays \in BOOLEAN
    /\ Len(queue) <= MaxQueue
    /\ \A k \in Kinds : marks[k] \in 0..MaxSteps
    /\ inFlight \in {"none", "pause", "play"}

\* The driver's own pause, play and seeks are never someone else's, and never room commands.
OwnEventsAreOwn == ~ownAsForeign
\* The person's pause right after the driver's own pause or play is theirs (no time window swallows it).
PersonEventsAreTheirs == ~foreignAsOwn
\* Done, the lock screen, a call, a frozen page, the end of the media and a new source never command the room.
NoSystemCommand == ~sysCommand
NoCommandWithoutControl == ~noControl
\* The driver does not undo the person's change while it settles, nor a sent pause before moss answers.
PersonChangeNotUndone == ~undone
=============================================================================
