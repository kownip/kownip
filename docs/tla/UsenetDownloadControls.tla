------------------------- MODULE UsenetDownloadControls -------------------------
(***************************************************************************)
(* The pause and the speed limit of the built-in Usenet downloader         *)
(* (`crates/download/src/engine_usenet/control.rs`: `Gate`, `Limiter`,     *)
(* `Pause`; the download loop and `clear_to_go` in `engine_usenet/mod.rs`; *)
(* `UsenetRuntime::{set_pause, set_speed_limit}`), against the request     *)
(* slots of the NNTP client (`crates/usenet/src/nntp/downloads.rs`).       *)
(*                                                                         *)
(* Downloads (`Downloads`), one stream and one health check (`Streams`,    *)
(* `Checks`) share `MaxConn` request slots. A download is a job's          *)
(* `download()` of one file, in the order of the code:                     *)
(*                                                                         *)
(*   new     the job's `run()` calls `clear_to_go` before its check: not   *)
(*           paused -> `open`; paused -> parked in `Gate::wait_open`       *)
(*           (`cgsw`), released by `Leave`.                                *)
(*   open    the file is created (`.kownip-partial`, `PartialGuard`) and   *)
(*           the `Activity` of the download starts counting.               *)
(*   top     the loop top: `gate.is_paused()` read. Paused -> `rel`.       *)
(*   rel     `reader.release_ahead()`: the fetches ahead of the read       *)
(*           position are aborted (`abort_all`), the buffered article and  *)
(*           its budget go. A fetch that a request already streamed from   *)
(*           is not aborted but finishes in the background (`Reader::      *)
(*           cancel`): it keeps its slot until then (`dr`), it never gets  *)
(*           a new one.                                                    *)
(*   rel2    the `Activity` is dropped.                                    *)
(*   cgl     `clear_to_go`: `is_paused()` read again; not paused ->        *)
(*           `reacq`; paused -> `held`, parked in `wait_open` (`cglw`).    *)
(*   reacq   a new `Activity`; back to the read.                           *)
(*   read    one `read` of the reader: takes the buffered article (and,    *)
(*           the first time, schedules the read-ahead fetch), or starts    *)
(*           the fetch it needs. Only a read schedules a fetch.            *)
(*   charge  `limiter.charge(n)`: no limit -> back to `top` at once;       *)
(*           a limit -> `throttled` until the debt is paid. The download   *)
(*           keeps its `Activity` there (it is running, slowly).           *)
(*                                                                         *)
(* `Gate::wait_open` is `Chk` (read the pause; mark it seen), `Wake` (a    *)
(* `set` was made since: read again), `Fire` (the timer of a timed pause   *)
(* fired). `Gate::set` is `SetNone`, `SetIndef`, `SetTimed`: a set that    *)
(* changes the pause replaces it and bumps the version a waiter compares   *)
(* with the one it saw; a set of the value already set wakes no one        *)
(* (`send_if_modified`), so it is no step here. The select! of the code    *)
(* picks any ready branch, so `Fire` and `Wake` may both be enabled.       *)
(*                                                                         *)
(* Recheck = TRUE: the code since the fix `fix(download): wait out a pause *)
(* set as an older timer fires`. When the timer fires the wait returns     *)
(* only if the pause in the channel is still the `Pause::Until(at)` it     *)
(* slept for (a comparison of the value, not of the clock); any other      *)
(* pause goes round the loop (`Chk`) and is waited out (the doc comment of *)
(* `wait_open`: "A new pause set while waiting is waited out too").        *)
(* Recheck = FALSE: the code before the fix (up to 9f1da217).              *)
(* `sleep(left) => return` returns at once, whatever was set since.        *)
(* `UsenetDownloadControlsOld.cfg` breaks `ReleasedOnlyWhenOpen` with it.  *)
(*                                                                         *)
(* ParkReleases = FALSE: the gate sits inside the slot of a fetch: a fetch *)
(* the pause finds keeps its slot, and finishes only once the gate opens.  *)
(* `UsenetDownloadControlsParkHolds.cfg` breaks `ParkedHoldNothing`.       *)
(*                                                                         *)
(* Time is a clock `now` of 0..MaxTime ticks. A timed pause is `until`; it *)
(* is over once `until <= now` (`Gate::current`). The sleep of a waiter is *)
(* `wat`, the `until` it read. Cancelling is the environment (`Cancel`);  *)
(* a download observes it at its awaits (`CancelExit`): `wait_open`, the   *)
(* read, `charge`, and `run_until_cancelled` polls the token first.        *)
(*                                                                         *)
(* Streams and health checks are not in the gate or the limiter: no code   *)
(* path of them refers to `flow.gate` or `flow.limiter` (grep over         *)
(* `crates/`: only `engine_usenet/mod.rs` `download`/`clear_to_go`, the    *)
(* setters of `runtime.rs` and `snapshot.rs`). Their only wait is for a    *)
(* slot, so they are in this model with no control step at all.            *)
(*                                                                         *)
(* Lanes (`Lanes::{fits, blocks, queued}`): a stream is the most urgent, a *)
(* download waits for one; the download queue never holds the last slots   *)
(* (`QueueCap` = MaxConn - `health_reserve`); a health check waits for a   *)
(* queue waiter that fits. The pool itself is `UsenetPoolAdmission`.       *)
(*                                                                         *)
(* Merged steps (no other thread can tell them from one): `ReadEof` and    *)
(* `CancelExit` drop the activity, the partial file guard and the reader   *)
(* together; the limiter's FIFO `turn` is not modelled (downloads that     *)
(* wait for their turn are `throttled` too).                               *)
(***************************************************************************)
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS
    Downloads,      \* the downloads of the runtime
    Streams,        \* playback readers (never gated or limited)
    Checks,         \* health checks (never gated or limited)
    MaxConn,        \* request slots
    QueueCap,       \* most slots the downloads hold: MaxConn - health_reserve
    MaxTime,        \* ticks of the clock
    MaxGateEvents,  \* `Gate::set` calls: pause, timed pause, resume
    MaxTimers,      \* of those, timed pauses
    MaxLimitEvents, \* `Limiter::set` calls
    MaxReads,       \* reads (articles) of the file
    Recheck,        \* BOOLEAN: the wait reads the pause again when its timer fires
    ParkReleases    \* BOOLEAN: a paused download lets go of its fetches

Others == Streams \union Checks

\* Downloads are interchangeable (safety runs only).
DownloadSym == Permutations(Downloads)

VARIABLES
    pause,    \* "none" | "indef" | "timed": the `Gate`
    until,    \* the end of a timed pause
    now,      \* the clock
    ver,      \* `Gate::set` calls made: the version of the watch channel
    timers,   \* timed pauses set
    lim,      \* a speed limit is set
    lev,      \* `Limiter::set` calls made
    ph,       \* [Downloads -> phase]
    w,        \* [Downloads -> the state of its `wait_open`]
    seen,     \* [Downloads -> the version its `wait_open` has seen]
    wat,      \* [Downloads -> the end of the timed pause its timer sleeps for]
    fq,       \* [Downloads -> its read-ahead fetch: none | wait | hold]
    dr,       \* [Downloads -> fetches finishing in the background, holding a slot]
    buf,      \* [Downloads -> an article is fetched and buffered]
    act,      \* [Downloads -> its `Activity` counts]
    held,     \* [Downloads -> `Job::held`]
    partial,  \* [Downloads -> `.kownip-partial` exists]
    reads,    \* [Downloads -> articles read]
    cx,       \* [Downloads -> its `CancellationToken` fired]
    oph,      \* [Others -> idle | want | hold | fin]
    free,     \* request slots nobody holds
    acts,     \* `Signals::downloads` (downloads running)
    bad       \* a wait returned while the pause was in force

vars == <<pause, until, now, ver, timers, lim, lev, ph, w, seen, wat, fq, dr, buf,
          act, held, partial, reads, cx, oph, free, acts, bad>>

Phases == {"new", "cgsw", "open", "top", "rel", "rel2", "cgl", "cglw", "reacq",
           "read", "charge", "throttled", "done", "cancelled"}
Finished == {"done", "cancelled"}
ParkedPhases == {"cgsw", "cglw"}
\* The download has let go of everything and waits for the pause to end.
AtGate == {"cgsw", "cgl", "cglw"}

TypeOK ==
    /\ pause \in {"none", "indef", "timed"}
    /\ until \in 0..MaxTime
    /\ now \in 0..MaxTime
    /\ ver \in 0..MaxGateEvents
    /\ timers \in 0..MaxTimers
    /\ lim \in BOOLEAN
    /\ lev \in 0..MaxLimitEvents
    /\ ph \in [Downloads -> Phases]
    /\ w \in [Downloads -> {"none", "chk", "indef", "timed", "done"}]
    /\ seen \in [Downloads -> 0..MaxGateEvents]
    /\ wat \in [Downloads -> 0..MaxTime]
    /\ fq \in [Downloads -> {"none", "wait", "hold"}]
    /\ dr \in [Downloads -> 0..(MaxReads + 1)]
    /\ buf \in [Downloads -> BOOLEAN]
    /\ act \in [Downloads -> BOOLEAN]
    /\ held \in [Downloads -> BOOLEAN]
    /\ partial \in [Downloads -> BOOLEAN]
    /\ reads \in [Downloads -> 0..MaxReads]
    /\ cx \in [Downloads -> BOOLEAN]
    /\ oph \in [Others -> {"idle", "want", "hold", "fin"}]
    /\ free \in 0..MaxConn
    /\ acts \in 0..Cardinality(Downloads)
    /\ bad \in BOOLEAN

Init ==
    /\ pause = "none" /\ until = 0 /\ now = 0 /\ ver = 0 /\ timers = 0
    /\ lim = FALSE /\ lev = 0
    /\ ph = [d \in Downloads |-> "new"]
    /\ w = [d \in Downloads |-> "none"]
    /\ seen = [d \in Downloads |-> 0]
    /\ wat = [d \in Downloads |-> 0]
    /\ fq = [d \in Downloads |-> "none"]
    /\ dr = [d \in Downloads |-> 0]
    /\ buf = [d \in Downloads |-> FALSE]
    /\ act = [d \in Downloads |-> FALSE]
    /\ held = [d \in Downloads |-> FALSE]
    /\ partial = [d \in Downloads |-> FALSE]
    /\ reads = [d \in Downloads |-> 0]
    /\ cx = [d \in Downloads |-> FALSE]
    /\ oph = [o \in Others |-> "idle"]
    /\ free = MaxConn
    /\ acts = 0
    /\ bad = FALSE

\* `Gate::current(now)`: a timed pause whose time has come is over.
IsPaused == pause = "indef" \/ (pause = "timed" /\ until > now)

StreamWaiting == \E s \in Streams : oph[s] = "want"

RECURSIVE SumDr(_)
SumDr(S) == IF S = {} THEN 0
            ELSE LET d == CHOOSE x \in S : TRUE IN dr[d] + SumDr(S \ {d})

\* Slots the downloads hold: fetches in flight and fetches finishing.
DlHeld == Cardinality({d \in Downloads : fq[d] = "hold"}) + SumDr(Downloads)

\* ---- The environment: the administrator and the clock ----

\* `Gate::set(None)`: resume by hand. Setting the pause that is set wakes no one.
SetNone ==
    /\ ver < MaxGateEvents
    /\ pause # "none"
    /\ pause' = "none" /\ until' = 0
    /\ ver' = ver + 1
    /\ UNCHANGED <<now, timers, lim, lev, ph, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, bad>>

\* `Gate::set(Some(Pause::Indefinite))`.
SetIndef ==
    /\ ver < MaxGateEvents
    /\ pause # "indef"
    /\ pause' = "indef" /\ until' = 0
    /\ ver' = ver + 1
    /\ UNCHANGED <<now, timers, lim, lev, ph, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, bad>>

\* `Gate::set(Some(Pause::Until(at)))`: the end may already be past.
SetTimed(at) ==
    /\ ver < MaxGateEvents
    /\ timers < MaxTimers
    /\ ~(pause = "timed" /\ until = at)
    /\ pause' = "timed" /\ until' = at
    /\ ver' = ver + 1
    /\ timers' = timers + 1
    /\ UNCHANGED <<now, lim, lev, ph, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, bad>>

Tick ==
    /\ now < MaxTime
    /\ now' = now + 1
    /\ UNCHANGED <<pause, until, ver, timers, lim, lev, ph, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

\* `Limiter::set`.
SetLimit(b) ==
    /\ lev < MaxLimitEvents
    /\ lim # b
    /\ lim' = b /\ lev' = lev + 1
    /\ UNCHANGED <<pause, until, now, ver, timers, ph, w, seen, wat, fq, dr, buf, act,
                   held, partial, reads, cx, oph, free, acts, bad>>

\* The `CancellationToken` of the job fires (`remove`, `halt`).
Cancel(d) ==
    /\ \A e \in Downloads : ~cx[e]   \* one cancel in a run: the bound
    /\ ph[d] \notin Finished
    /\ cx' = [cx EXCEPT ![d] = TRUE]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, w, seen, wat, fq, dr,
                   buf, act, held, partial, reads, oph, free, acts, bad>>

\* ---- A download ----

\* `run()`: cancelled before the gate.
StartCancelled(d) ==
    /\ ph[d] = "new" /\ cx[d]
    /\ ph' = [ph EXCEPT ![d] = "cancelled"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

\* `clear_to_go` at the start of the check: not paused, returns `true`.
StartPass(d) ==
    /\ ph[d] = "new" /\ ~cx[d]
    /\ ~IsPaused
    /\ ph' = [ph EXCEPT ![d] = "open"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

\* `clear_to_go`: paused; `set_held(true)`, `wait_open` subscribes.
StartPark(d) ==
    /\ ph[d] = "new" /\ ~cx[d]
    /\ IsPaused
    /\ ph' = [ph EXCEPT ![d] = "cgsw"]
    /\ held' = [held EXCEPT ![d] = TRUE]
    /\ w' = [w EXCEPT ![d] = "chk"]
    /\ seen' = [seen EXCEPT ![d] = ver]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, wat, fq, dr, buf, act,
                   partial, reads, cx, oph, free, acts, bad>>

\* `download()` for one file: cancel check, `Activity::download`, the partial file.
Open(d) ==
    /\ ph[d] = "open"
    /\ IF cx[d]
       THEN /\ ph' = [ph EXCEPT ![d] = "cancelled"]
            /\ UNCHANGED <<act, acts, partial>>
       ELSE /\ ph' = [ph EXCEPT ![d] = "top"]
            /\ act' = [act EXCEPT ![d] = TRUE]
            /\ acts' = acts + 1
            /\ partial' = [partial EXCEPT ![d] = TRUE]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   held, reads, cx, oph, free, bad>>

\* The loop top: `gate.is_paused()`.
TopPaused(d) ==
    /\ ph[d] = "top" /\ IsPaused
    /\ ph' = [ph EXCEPT ![d] = "rel"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

TopOpen(d) ==
    /\ ph[d] = "top" /\ ~IsPaused
    /\ ph' = [ph EXCEPT ![d] = "read"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

\* `reader.release_ahead()`: the fetches ahead are aborted. One that a request
\* already streamed from keeps its slot until it has finished (`dr`).
\* ParkReleases = FALSE: the download keeps them.
Release(d) ==
    /\ ph[d] = "rel"
    /\ ph' = [ph EXCEPT ![d] = "rel2"]
    /\ IF ParkReleases
       THEN /\ fq' = [fq EXCEPT ![d] = "none"]
            /\ dr' = [dr EXCEPT ![d] = IF fq[d] = "hold" THEN @ + 1 ELSE @]
            /\ buf' = [buf EXCEPT ![d] = FALSE]
       ELSE UNCHANGED <<fq, dr, buf>>
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, act, held,
                   partial, reads, cx, oph, free, acts, bad>>

\* `drop(activity.take())`.
DropAct(d) ==
    /\ ph[d] = "rel2"
    /\ ph' = [ph EXCEPT ![d] = "cgl"]
    /\ act' = [act EXCEPT ![d] = FALSE]
    /\ acts' = acts - 1
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   held, partial, reads, cx, oph, free, bad>>

\* `clear_to_go` in the loop: not paused any more.
GoPass(d) ==
    /\ ph[d] = "cgl" /\ ~IsPaused
    /\ ph' = [ph EXCEPT ![d] = "reacq"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

GoPark(d) ==
    /\ ph[d] = "cgl" /\ IsPaused
    /\ ph' = [ph EXCEPT ![d] = "cglw"]
    /\ held' = [held EXCEPT ![d] = TRUE]
    /\ w' = [w EXCEPT ![d] = "chk"]
    /\ seen' = [seen EXCEPT ![d] = ver]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, wat, fq, dr, buf, act,
                   partial, reads, cx, oph, free, acts, bad>>

\* `activity = Some(Activity::download(..))`.
Reacq(d) ==
    /\ ph[d] = "reacq"
    /\ ph' = [ph EXCEPT ![d] = "read"]
    /\ act' = [act EXCEPT ![d] = TRUE]
    /\ acts' = acts + 1
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   held, partial, reads, cx, oph, free, bad>>

\* ---- `Gate::wait_open` of a parked download ----

\* `borrow_and_update`: reads the pause and marks the version seen.
Chk(d) ==
    /\ ph[d] \in ParkedPhases /\ w[d] = "chk"
    /\ seen' = [seen EXCEPT ![d] = ver]
    /\ \/ /\ pause = "none"
          /\ w' = [w EXCEPT ![d] = "done"] /\ UNCHANGED wat
       \/ /\ pause = "indef"
          /\ w' = [w EXCEPT ![d] = "indef"] /\ UNCHANGED wat
       \* `at.duration_since(now)` is an error when the time has passed, and
       \* `sleep(0)` returns on its first poll: either way the wait returns.
       \/ /\ pause = "timed" /\ until <= now
          /\ w' = [w EXCEPT ![d] = "done"] /\ UNCHANGED wat
       \/ /\ pause = "timed" /\ until > now
          /\ w' = [w EXCEPT ![d] = "timed"]
          /\ wat' = [wat EXCEPT ![d] = until]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, bad>>

\* `changes.changed()` fired: a `set` was made since the pause was read.
Wake(d) ==
    /\ ph[d] \in ParkedPhases /\ w[d] \in {"indef", "timed"} /\ ver # seen[d]
    /\ w' = [w EXCEPT ![d] = "chk"]
    /\ wat' = [wat EXCEPT ![d] = 0]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, seen, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

\* `sleep(left)` fired. With `Recheck` the wait returns only when the channel still
\* holds the `Pause::Until(at)` it slept for, else it goes round to `Chk`; without it
\* (the code before the fix) it returns at once.
Fire(d) ==
    /\ ph[d] \in ParkedPhases /\ w[d] = "timed" /\ now >= wat[d]
    /\ LET stillThatPause == pause = "timed" /\ until = wat[d]
           returns == ~Recheck \/ stillThatPause
       IN /\ w' = [w EXCEPT ![d] = IF returns THEN "done" ELSE "chk"]
          /\ bad' = (bad \/ (returns /\ IsPaused))
    /\ wat' = [wat EXCEPT ![d] = 0]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, seen, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts>>

\* `wait_open` returned: `Parked` drops, `set_held(false)`, `clear_to_go` returns `true`.
Leave(d) ==
    /\ ph[d] \in ParkedPhases /\ w[d] = "done"
    /\ ph' = [ph EXCEPT ![d] = IF ph[d] = "cgsw" THEN "open" ELSE "reacq"]
    /\ w' = [w EXCEPT ![d] = "none"]
    /\ held' = [held EXCEPT ![d] = FALSE]
    /\ seen' = [seen EXCEPT ![d] = 0]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, wat, fq, dr, buf, act,
                   partial, reads, cx, oph, free, acts, bad>>

\* ---- The read, the limiter ----

\* A read takes the buffered article and schedules the read-ahead fetch.
ReadTake(d) ==
    /\ ph[d] = "read" /\ ~cx[d]
    /\ buf[d] /\ reads[d] < MaxReads
    /\ buf' = [buf EXCEPT ![d] = FALSE]
    /\ fq' = [fq EXCEPT ![d] = IF fq[d] = "none" THEN "wait" ELSE fq[d]]
    /\ reads' = [reads EXCEPT ![d] = @ + 1]
    /\ ph' = [ph EXCEPT ![d] = "charge"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, dr, act, held,
                   partial, cx, oph, free, acts, bad>>

\* A read with nothing buffered and nothing fetching starts its fetch.
ReadFetch(d) ==
    /\ ph[d] = "read" /\ ~cx[d]
    /\ ~buf[d] /\ fq[d] = "none" /\ reads[d] < MaxReads
    /\ fq' = [fq EXCEPT ![d] = "wait"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, w, seen, wat, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

\* The read returns 0: the file is complete. The activity, the partial file and the
\* reader (its fetches) go.
ReadEof(d) ==
    /\ ph[d] = "read" /\ ~cx[d]
    /\ reads[d] = MaxReads
    /\ ph' = [ph EXCEPT ![d] = "done"]
    /\ act' = [act EXCEPT ![d] = FALSE]
    /\ acts' = acts - 1
    /\ partial' = [partial EXCEPT ![d] = FALSE]
    /\ dr' = [dr EXCEPT ![d] = IF fq[d] = "hold" THEN @ + 1 ELSE @]
    /\ fq' = [fq EXCEPT ![d] = "none"]
    /\ buf' = [buf EXCEPT ![d] = FALSE]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, held, reads,
                   cx, oph, free, bad>>

\* `limiter.charge`: with no limit it returns at once.
Charge(d) ==
    /\ ph[d] = "charge" /\ ~cx[d]
    /\ ph' = [ph EXCEPT ![d] = IF lim THEN "throttled" ELSE "top"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

\* The debt is paid, or the limit went (`changes.changed()`).
Unthrottle(d) ==
    /\ ph[d] = "throttled"
    /\ ph' = [ph EXCEPT ![d] = "top"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, oph, free, acts, bad>>

\* A await of the download saw the token fired: `wait_open`, the read and `charge` are
\* inside `run_until_cancelled`. `Parked`, the partial file guard, the activity and the
\* reader drop on the way out.
CancelExit(d) ==
    /\ ph[d] \in {"cgsw", "cglw", "read", "charge", "throttled"} /\ cx[d]
    /\ ph' = [ph EXCEPT ![d] = "cancelled"]
    /\ w' = [w EXCEPT ![d] = "none"]
    /\ held' = [held EXCEPT ![d] = FALSE]
    /\ partial' = [partial EXCEPT ![d] = FALSE]
    /\ acts' = IF act[d] THEN acts - 1 ELSE acts
    /\ act' = [act EXCEPT ![d] = FALSE]
    /\ dr' = [dr EXCEPT ![d] = IF fq[d] = "hold" THEN @ + 1 ELSE @]
    /\ fq' = [fq EXCEPT ![d] = "none"]
    /\ buf' = [buf EXCEPT ![d] = FALSE]
    /\ seen' = [seen EXCEPT ![d] = 0]
    /\ wat' = [wat EXCEPT ![d] = 0]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, reads, cx, oph,
                   free, bad>>

\* ---- The request slots ----

\* A fetch of the download queue gets a slot: a stream waiting is more urgent, and the
\* queue never holds the last slots.
Acquire(d) ==
    /\ fq[d] = "wait"
    /\ free > 0
    /\ ~StreamWaiting
    /\ DlHeld < QueueCap
    /\ fq' = [fq EXCEPT ![d] = "hold"]
    /\ free' = free - 1
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, w, seen, wat, dr, buf,
                   act, held, partial, reads, cx, oph, acts, bad>>

\* The request finishes: its article is buffered. With ParkReleases = FALSE it waits for
\* the gate while the download is at it.
Complete(d) ==
    /\ fq[d] = "hold"
    /\ ParkReleases \/ ph[d] \notin {"rel2", "cgl", "cglw"}
    /\ fq' = [fq EXCEPT ![d] = "none"]
    /\ buf' = [buf EXCEPT ![d] = TRUE]
    /\ free' = free + 1
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, w, seen, wat, dr, act,
                   held, partial, reads, cx, oph, acts, bad>>

\* A fetch that was let go of finishes in the background and returns its slot.
Drain(d) ==
    /\ dr[d] > 0
    /\ dr' = [dr EXCEPT ![d] = @ - 1]
    /\ free' = free + 1
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, w, seen, wat, fq, buf,
                   act, held, partial, reads, cx, oph, acts, bad>>

\* ---- Streams and health checks: a slot, nothing else ----

OWant(o) ==
    /\ oph[o] = "idle"
    /\ oph' = [oph EXCEPT ![o] = "want"]
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, free, acts, bad>>

OAcquire(o) ==
    /\ oph[o] = "want"
    /\ free > 0
    /\ o \in Checks =>
           /\ ~StreamWaiting
           /\ ~(\E d \in Downloads : fq[d] = "wait" /\ DlHeld < QueueCap)
    /\ oph' = [oph EXCEPT ![o] = "hold"]
    /\ free' = free - 1
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, acts, bad>>

ORelease(o) ==
    /\ oph[o] = "hold"
    /\ oph' = [oph EXCEPT ![o] = "fin"]
    /\ free' = free + 1
    /\ UNCHANGED <<pause, until, now, ver, timers, lim, lev, ph, w, seen, wat, fq, dr, buf,
                   act, held, partial, reads, cx, acts, bad>>

Next ==
    \/ SetNone \/ SetIndef \/ (\E at \in 0..MaxTime : SetTimed(at))
    \/ Tick \/ SetLimit(TRUE) \/ SetLimit(FALSE)
    \/ \E d \in Downloads :
           Cancel(d) \/ StartCancelled(d) \/ StartPass(d) \/ StartPark(d) \/ Open(d)
           \/ TopPaused(d) \/ TopOpen(d) \/ Release(d) \/ DropAct(d)
           \/ GoPass(d) \/ GoPark(d) \/ Reacq(d)
           \/ Chk(d) \/ Wake(d) \/ Fire(d) \/ Leave(d)
           \/ ReadTake(d) \/ ReadFetch(d) \/ ReadEof(d) \/ Charge(d) \/ Unthrottle(d)
           \/ CancelExit(d) \/ Acquire(d) \/ Complete(d) \/ Drain(d)
    \/ \E o \in Others : OWant(o) \/ OAcquire(o) \/ ORelease(o)

\* Everything the code does by itself happens in the end; the administrator and the
\* cancel are free to never act.
Fairness ==
    /\ WF_vars(Tick)
    /\ \A d \in Downloads :
        /\ WF_vars(StartCancelled(d)) /\ WF_vars(StartPass(d)) /\ WF_vars(StartPark(d))
        /\ WF_vars(Open(d)) /\ WF_vars(TopPaused(d)) /\ WF_vars(TopOpen(d))
        /\ WF_vars(Release(d)) /\ WF_vars(DropAct(d))
        /\ WF_vars(GoPass(d)) /\ WF_vars(GoPark(d)) /\ WF_vars(Reacq(d))
        /\ WF_vars(Chk(d)) /\ WF_vars(Wake(d)) /\ WF_vars(Fire(d)) /\ WF_vars(Leave(d))
        /\ WF_vars(ReadTake(d)) /\ WF_vars(ReadFetch(d)) /\ WF_vars(ReadEof(d))
        /\ WF_vars(Charge(d)) /\ WF_vars(Unthrottle(d)) /\ WF_vars(CancelExit(d))
        /\ WF_vars(Acquire(d)) /\ WF_vars(Complete(d)) /\ WF_vars(Drain(d))
    /\ \A o \in Others : WF_vars(OAcquire(o)) /\ WF_vars(ORelease(o))

Spec == Init /\ [][Next]_vars /\ Fairness

\* ---- Safety ----

\* A wait returns only when no pause is in force: a timed pause does not resume
\* early, and a pause set after an older timer was armed is waited out.
ReleasedOnlyWhenOpen == ~bad

\* A download waiting for a pause holds no slot, no read-ahead and no activity.
\* (A fetch a request already streamed from finishes in the background: `dr`.)
ParkedHoldNothing ==
    \A d \in Downloads :
        ph[d] \in AtGate => (fq[d] = "none" /\ ~buf[d] /\ ~act[d])

\* A read schedules a fetch; waiting for the pause or the limiter does not.
\* A fetch scheduled before the wait may still be on its way.
NoFetchWhileWaiting ==
    [][\A d \in Downloads :
        (ph[d] \in AtGate \/ ph[d] = "throttled")
            => (fq'[d] = "wait" => fq[d] = "wait")]_vars

\* Every slot is free, held by a fetch of a download, or held by a stream or a check.
SlotsConserved ==
    free + DlHeld + Cardinality({o \in Others : oph[o] = "hold"}) = MaxConn

\* The count of `Signals::downloads` is the downloads that run.
ActivityCounted == acts = Cardinality({d \in Downloads : act[d]})

\* `held` and `Gate::parked` agree with where the download is.
HeldMatchesWait ==
    \A d \in Downloads :
        /\ held[d] = (w[d] # "none")
        /\ (ph[d] \in ParkedPhases) = (w[d] # "none")

\* A cancelled or finished download keeps no slot of its own, no activity, no partial
\* file and no wait. A fetch that finishes in the background still counts in `dr`.
FinishedHoldsNothing ==
    \A d \in Downloads :
        ph[d] \in Finished =>
            (~act[d] /\ ~partial[d] /\ ~held[d] /\ w[d] = "none"
             /\ fq[d] = "none" /\ ~buf[d])

\* ---- Liveness ----

\* Once the pause is over for good (resumed by hand, or a timed one that ran out),
\* no download stays parked.
NoneParkedForever ==
    (<>[](~IsPaused)) =>
        \A d \in Downloads : [](w[d] # "none" => <>(w[d] = "none"))

\* ... and each download finishes, throttled or not.
AllFinishOnceOpen ==
    (<>[](~IsPaused)) =>
        \A d \in Downloads : <>(ph[d] \in Finished)

\* A cancel is answered whatever the pause: a parked download returns at once.
CancelReturns ==
    \A d \in Downloads : [](cx[d] => <>(ph[d] \in Finished))

\* The requests a download let go of finish and return their slot.
DrainsFinish ==
    \A d \in Downloads : [](dr[d] > 0 => <>(dr[d] = 0))

\* A stream or a health check gets its slot whether the downloads are paused, throttled
\* or running.
OthersServed ==
    \A o \in Others : [](oph[o] = "want" => <>(oph[o] = "hold"))

=============================================================================
\* Real code: `crates/download/src/engine_usenet/{control.rs, mod.rs, runtime.rs}`,
\* `crates/usenet/src/nntp/downloads.rs`, `crates/usenet/src/reader/mod.rs` (`release_ahead`)
