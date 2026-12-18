------------------------- MODULE UsenetDownloadControls -------------------------
(***************************************************************************)
(* The pause and the speed limit of the built-in Usenet downloader         *)
(* (`crates/download/src/engine_usenet/control.rs`: `Gate`, `Limiter`,     *)
(* `Pause`; the download loop and `clear_to_go` in `engine_usenet/mod.rs`; *)
(* `UsenetRuntime::{set_pause, set_speed_limit}`), against the request     *)
(* slots of the NNTP client (`crates/usenet/src/nntp/downloads.rs`).       *)
(*                                                                         *)
(* Downloaders (`Downloaders`): each built-in Usenet client is a          *)
(* `UsenetRuntime` of its own in `UsenetRuntimes` (`runtime.rs`).          *)
(* `UsenetRuntime::start` makes its own `Flow` (gate, limiter) and its own *)
(* NNTP `Client`, and hands both to its one `UsenetEngine` (`start_on`);   *)
(* `set_pause`/`set_speed_limit` of a runtime write its own `flow`. So the *)
(* gate, the limiter, the request slots and `Signals` (`acts`) are per     *)
(* downloader here: `Owner` maps each download, stream and check to the    *)
(* downloader it runs on. `pause`, `until`, `lim` are what the setters of  *)
(* each downloader were last called with.                                  *)
(* SharedFlow = TRUE (broken variant): one `Flow` for every downloader,    *)
(* the shape of the single runtime before `892a10ff`: the gate and the     *)
(* limiter hold what the last setter on any downloader set (`glast`,       *)
(* `llast`). `UsenetDownloadControlsSharedFlow.cfg` must break             *)
(* `PauseParksOnlyItsOwn`.                                                 *)
(*                                                                         *)
(* Downloads (`Downloads`), streams and health checks (`Streams`,          *)
(* `Checks`) of one downloader share its `MaxConn` request slots. A        *)
(* download is a job's `download()` of one file, in the order of the code: *)
(*                                                                         *)
(*   new     the job's `run()` calls `clear_to_go` before its check: not   *)
(*           paused -> `open`; paused -> parked in `Gate::wait_open`       *)
(*           (`cgsw`), released by `Leave`.                                *)
(*   open    the partial file is opened (`.kownip-partial`, cut to its     *)
(*           checkpoint) and the `Activity` of the download starts         *)
(*           counting.                                                     *)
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
(* `crates/`: only `engine_usenet/mod.rs` `download`/`clear_to_go`,        *)
(* `engine_usenet/unpack.rs` `fetch_segments`, the setters of `runtime.rs` *)
(* and `snapshot.rs`). Their only wait is for a slot, so they are in this  *)
(* model with no control step at all.                                      *)
(*                                                                         *)
(* `Work::fetch_segments` (`engine_usenet/unpack.rs`) downloads a posted   *)
(* file as it was posted, in the same order as `download()`: the loop top  *)
(* reads `gate.is_paused()`; paused, it drops the fetches it asked ahead   *)
(* (`bodies`) and then its `Activity`, and parks in `clear_to_go`; only    *)
(* `bodies.next()` schedules a fetch; `charge` after a body arrived. Its   *)
(* fetches are not a `SegmentReader`'s: a dropped one is aborted.          *)
(*                                                                         *)
(* Lanes (`Lanes::{fits, blocks, queued}`): a stream is the most urgent, a *)
(* download waits for one; the download queue never holds the last slots   *)
(* (`QueueCap` = MaxConn - `health_reserve`); a health check waits for a   *)
(* queue waiter that fits. The pool itself is `UsenetPoolAdmission`.       *)
(*                                                                         *)
(* Merged steps (no other thread can tell them from one): `ReadEof` drops  *)
(* the activity and the reader and renames the partial file; `CancelExit`  *)
(* drops the activity and the reader and keeps the partial file (`keep`:   *)
(* synced, its checkpoint saved, for the next start; `remove` deletes it   *)
(* once the task ended, see `UsenetDownloaderJobs`); the limiter's FIFO    *)
(* `turn` is not modelled (downloads that wait for their turn are          *)
(* `throttled` too).                                                       *)
(***************************************************************************)
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS
    Downloaders,    \* the built-in Usenet clients: one `UsenetRuntime` each
    Downloads,      \* the downloads (each on one downloader, `Owner`)
    Streams,        \* playback readers (never gated or limited)
    Checks,         \* health checks (never gated or limited)
    MaxConn,        \* request slots of each downloader's client
    QueueCap,       \* most slots its downloads hold: MaxConn - health_reserve
    MaxTime,        \* ticks of the clock
    MaxGateEvents,  \* `Gate::set` calls, on all downloaders: pause, timed pause, resume
    MaxTimers,      \* of those, timed pauses
    MaxLimitEvents, \* `Limiter::set` calls, on all downloaders
    MaxReads,       \* reads (articles) of the file
    Recheck,        \* BOOLEAN: the wait reads the pause again when its timer fires
    ParkReleases,   \* BOOLEAN: a paused download lets go of its fetches
    SharedFlow      \* BOOLEAN: one `Flow` for all downloaders (broken variant)

Others == Streams \union Checks

\* The downloader each download, stream and check runs on: every downloader has at
\* least one download, and one stream or check when there are enough (with one
\* downloader, all are on it).
Owner == CHOOSE f \in [Downloads \union Others -> Downloaders] :
            \A k \in Downloaders :
                /\ \E d \in Downloads : f[d] = k
                /\ Cardinality(Others) >= Cardinality(Downloaders) => \E o \in Others : f[o] = k

\* Downloads are interchangeable (safety runs with one downloader only).
DownloadSym == Permutations(Downloads)

VARIABLES
    pause,    \* [Downloaders -> "none" | "indef" | "timed"]: its `set_pause`
    until,    \* [Downloaders -> the end of its timed pause]
    ver,      \* [Downloaders -> `Gate::set` calls on it: its watch version]
    gev,      \* `Gate::set` calls on all (the bound; with SharedFlow the version)
    timers,   \* timed pauses set
    glast,    \* SharedFlow: the downloader whose `set_pause` the one gate holds
    lim,      \* [Downloaders -> a speed limit is set on it]
    lev,      \* `Limiter::set` calls made
    llast,    \* SharedFlow: the downloader whose `set_speed_limit` the one limiter holds
    now,      \* the clock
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
    free,     \* [Downloaders -> request slots nobody holds]
    acts,     \* [Downloaders -> `Signals::downloads`]
    bad,      \* a wait returned while the pause of its gate was in force
    stray,    \* a download began to wait for a pause its downloader does not have
    paced     \* a download was throttled by a limit its downloader does not have

gateVars == <<pause, until, ver, gev, timers, glast>>
limVars == <<lim, lev, llast>>
dlVars == <<ph, w, seen, wat, fq, dr, buf, act, held, partial, reads, cx>>
ghostVars == <<bad, stray, paced>>

vars == <<gateVars, limVars, now, dlVars, oph, free, acts, ghostVars>>

Phases == {"new", "cgsw", "open", "top", "rel", "rel2", "cgl", "cglw", "reacq",
           "read", "charge", "throttled", "done", "cancelled"}
Finished == {"done", "cancelled"}
ParkedPhases == {"cgsw", "cglw"}
\* The download has let go of everything and waits for the pause to end.
AtGate == {"cgsw", "cgl", "cglw"}

TypeOK ==
    /\ pause \in [Downloaders -> {"none", "indef", "timed"}]
    /\ until \in [Downloaders -> 0..MaxTime]
    /\ ver \in [Downloaders -> 0..MaxGateEvents]
    /\ gev \in 0..MaxGateEvents
    /\ timers \in 0..MaxTimers
    /\ glast \in Downloaders
    /\ lim \in [Downloaders -> BOOLEAN]
    /\ lev \in 0..MaxLimitEvents
    /\ llast \in Downloaders
    /\ now \in 0..MaxTime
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
    /\ free \in [Downloaders -> 0..MaxConn]
    /\ acts \in [Downloaders -> 0..Cardinality(Downloads)]
    /\ bad \in BOOLEAN
    /\ stray \in BOOLEAN
    /\ paced \in BOOLEAN

First == CHOOSE k \in Downloaders : TRUE

Init ==
    /\ pause = [k \in Downloaders |-> "none"]
    /\ until = [k \in Downloaders |-> 0]
    /\ ver = [k \in Downloaders |-> 0]
    /\ gev = 0 /\ timers = 0 /\ glast = First
    /\ lim = [k \in Downloaders |-> FALSE]
    /\ lev = 0 /\ llast = First
    /\ now = 0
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
    /\ free = [k \in Downloaders |-> MaxConn]
    /\ acts = [k \in Downloaders |-> 0]
    /\ bad = FALSE /\ stray = FALSE /\ paced = FALSE

\* ---- What a download's engine reads: `self.flow` ----

\* The downloader whose setter the gate (limiter) of download d's engine holds: its
\* own runtime's `flow`; with SharedFlow the one `Flow`, set last by `glast` (`llast`).
GateOf(d) == IF SharedFlow THEN glast ELSE Owner[d]
LimOf(d) == IF SharedFlow THEN llast ELSE Owner[d]
\* The version of that gate's watch channel.
GVer(d) == IF SharedFlow THEN gev ELSE ver[Owner[d]]

\* `Gate::current(now)` of downloader k's pause: a timed pause whose time has come is over.
PausedK(k) == pause[k] = "indef" \/ (pause[k] = "timed" /\ until[k] > now)
\* `gate.is_paused()` as download d's engine reads it.
IsPaused(d) == PausedK(GateOf(d))

StreamWaiting(k) == \E s \in Streams : Owner[s] = k /\ oph[s] = "want"

RECURSIVE SumDr(_)
SumDr(S) == IF S = {} THEN 0
            ELSE LET d == CHOOSE x \in S : TRUE IN dr[d] + SumDr(S \ {d})

\* Slots the downloads of downloader k hold: fetches in flight and fetches finishing.
DlHeld(k) ==
    LET mine == {d \in Downloads : Owner[d] = k}
    IN Cardinality({d \in mine : fq[d] = "hold"}) + SumDr(mine)

\* ---- The environment: the administrator and the clock ----

\* `UsenetRuntime::set_pause` of downloader k (`apply_controls`, the pause route):
\* `Gate::set`. Setting the pause that is set wakes no one (no step).
SetPause(k, p, at) ==
    /\ gev < MaxGateEvents
    /\ ~(pause[k] = p /\ until[k] = at)
    /\ p = "timed" => timers < MaxTimers
    /\ pause' = [pause EXCEPT ![k] = p]
    /\ until' = [until EXCEPT ![k] = at]
    /\ ver' = [ver EXCEPT ![k] = @ + 1]
    /\ gev' = gev + 1
    /\ timers' = IF p = "timed" THEN timers + 1 ELSE timers
    /\ glast' = IF SharedFlow THEN k ELSE glast
    /\ UNCHANGED <<limVars, now, dlVars, oph, free, acts, ghostVars>>

Tick ==
    /\ now < MaxTime
    /\ now' = now + 1
    /\ UNCHANGED <<gateVars, limVars, dlVars, oph, free, acts, ghostVars>>

\* `UsenetRuntime::set_speed_limit` of downloader k: `Limiter::set`.
SetLimit(k, b) ==
    /\ lev < MaxLimitEvents
    /\ lim[k] # b
    /\ lim' = [lim EXCEPT ![k] = b] /\ lev' = lev + 1
    /\ llast' = IF SharedFlow THEN k ELSE llast
    /\ UNCHANGED <<gateVars, now, dlVars, oph, free, acts, ghostVars>>

\* The `CancellationToken` of the job fires (`remove`, `halt`).
Cancel(d) ==
    /\ \A e \in Downloads : ~cx[e]   \* one cancel in a run: the bound
    /\ ph[d] \notin Finished
    /\ cx' = [cx EXCEPT ![d] = TRUE]
    /\ UNCHANGED <<gateVars, limVars, now, ph, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, oph, free, acts, ghostVars>>

\* ---- A download ----

\* `run()`: cancelled before the gate.
StartCancelled(d) ==
    /\ ph[d] = "new" /\ cx[d]
    /\ ph' = [ph EXCEPT ![d] = "cancelled"]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, ghostVars>>

\* `clear_to_go` at the start of the check: not paused, returns `true`.
StartPass(d) ==
    /\ ph[d] = "new" /\ ~cx[d]
    /\ ~IsPaused(d)
    /\ ph' = [ph EXCEPT ![d] = "open"]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, ghostVars>>

\* `clear_to_go`: paused; `set_held(true)`, `wait_open` subscribes.
StartPark(d) ==
    /\ ph[d] = "new" /\ ~cx[d]
    /\ IsPaused(d)
    /\ ph' = [ph EXCEPT ![d] = "cgsw"]
    /\ held' = [held EXCEPT ![d] = TRUE]
    /\ w' = [w EXCEPT ![d] = "chk"]
    /\ seen' = [seen EXCEPT ![d] = GVer(d)]
    /\ stray' = (stray \/ ~PausedK(Owner[d]))
    /\ UNCHANGED <<gateVars, limVars, now, wat, fq, dr, buf, act, partial, reads, cx,
                   oph, free, acts, bad, paced>>

\* `download()` for one file: cancel check, `Activity::download`, the partial file.
Open(d) ==
    /\ ph[d] = "open"
    /\ IF cx[d]
       THEN /\ ph' = [ph EXCEPT ![d] = "cancelled"]
            /\ UNCHANGED <<act, acts, partial>>
       ELSE /\ ph' = [ph EXCEPT ![d] = "top"]
            /\ act' = [act EXCEPT ![d] = TRUE]
            /\ acts' = [acts EXCEPT ![Owner[d]] = @ + 1]
            /\ partial' = [partial EXCEPT ![d] = TRUE]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, held, reads, cx,
                   oph, free, ghostVars>>

\* The loop top: `gate.is_paused()`.
TopPaused(d) ==
    /\ ph[d] = "top" /\ IsPaused(d)
    /\ ph' = [ph EXCEPT ![d] = "rel"]
    /\ stray' = (stray \/ ~PausedK(Owner[d]))
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, bad, paced>>

TopOpen(d) ==
    /\ ph[d] = "top" /\ ~IsPaused(d)
    /\ ph' = [ph EXCEPT ![d] = "read"]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, ghostVars>>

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
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, act, held, partial, reads, cx,
                   oph, free, acts, ghostVars>>

\* `drop(activity.take())`.
DropAct(d) ==
    /\ ph[d] = "rel2"
    /\ ph' = [ph EXCEPT ![d] = "cgl"]
    /\ act' = [act EXCEPT ![d] = FALSE]
    /\ acts' = [acts EXCEPT ![Owner[d]] = @ - 1]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, held, partial,
                   reads, cx, oph, free, ghostVars>>

\* `clear_to_go` in the loop: not paused any more.
GoPass(d) ==
    /\ ph[d] = "cgl" /\ ~IsPaused(d)
    /\ ph' = [ph EXCEPT ![d] = "reacq"]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, ghostVars>>

GoPark(d) ==
    /\ ph[d] = "cgl" /\ IsPaused(d)
    /\ ph' = [ph EXCEPT ![d] = "cglw"]
    /\ held' = [held EXCEPT ![d] = TRUE]
    /\ w' = [w EXCEPT ![d] = "chk"]
    /\ seen' = [seen EXCEPT ![d] = GVer(d)]
    /\ stray' = (stray \/ ~PausedK(Owner[d]))
    /\ UNCHANGED <<gateVars, limVars, now, wat, fq, dr, buf, act, partial, reads, cx,
                   oph, free, acts, bad, paced>>

\* `activity = Some(Activity::download(..))`.
Reacq(d) ==
    /\ ph[d] = "reacq"
    /\ ph' = [ph EXCEPT ![d] = "read"]
    /\ act' = [act EXCEPT ![d] = TRUE]
    /\ acts' = [acts EXCEPT ![Owner[d]] = @ + 1]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, held, partial,
                   reads, cx, oph, free, ghostVars>>

\* ---- `Gate::wait_open` of a parked download ----

\* `borrow_and_update`: reads the pause of its gate and marks the version seen.
Chk(d) ==
    /\ ph[d] \in ParkedPhases /\ w[d] = "chk"
    /\ seen' = [seen EXCEPT ![d] = GVer(d)]
    /\ LET g == GateOf(d) IN
       \/ /\ pause[g] = "none"
          /\ w' = [w EXCEPT ![d] = "done"] /\ UNCHANGED wat
       \/ /\ pause[g] = "indef"
          /\ w' = [w EXCEPT ![d] = "indef"] /\ UNCHANGED wat
       \* `at.duration_since(now)` is an error when the time has passed, and
       \* `sleep(0)` returns on its first poll: either way the wait returns.
       \/ /\ pause[g] = "timed" /\ until[g] <= now
          /\ w' = [w EXCEPT ![d] = "done"] /\ UNCHANGED wat
       \/ /\ pause[g] = "timed" /\ until[g] > now
          /\ w' = [w EXCEPT ![d] = "timed"]
          /\ wat' = [wat EXCEPT ![d] = until[g]]
    /\ UNCHANGED <<gateVars, limVars, now, ph, fq, dr, buf, act, held, partial, reads,
                   cx, oph, free, acts, ghostVars>>

\* `changes.changed()` fired: a `set` was made on its gate since the pause was read.
Wake(d) ==
    /\ ph[d] \in ParkedPhases /\ w[d] \in {"indef", "timed"} /\ GVer(d) # seen[d]
    /\ w' = [w EXCEPT ![d] = "chk"]
    /\ wat' = [wat EXCEPT ![d] = 0]
    /\ UNCHANGED <<gateVars, limVars, now, ph, seen, fq, dr, buf, act, held, partial,
                   reads, cx, oph, free, acts, ghostVars>>

\* `sleep(left)` fired. With `Recheck` the wait returns only when the channel still
\* holds the `Pause::Until(at)` it slept for, else it goes round to `Chk`; without it
\* (the code before the fix) it returns at once.
Fire(d) ==
    /\ ph[d] \in ParkedPhases /\ w[d] = "timed" /\ now >= wat[d]
    /\ LET g == GateOf(d)
           stillThatPause == pause[g] = "timed" /\ until[g] = wat[d]
           returns == ~Recheck \/ stillThatPause
       IN /\ w' = [w EXCEPT ![d] = IF returns THEN "done" ELSE "chk"]
          /\ bad' = (bad \/ (returns /\ IsPaused(d)))
    /\ wat' = [wat EXCEPT ![d] = 0]
    /\ UNCHANGED <<gateVars, limVars, now, ph, seen, fq, dr, buf, act, held, partial,
                   reads, cx, oph, free, acts, stray, paced>>

\* `wait_open` returned: `Parked` drops, `set_held(false)`, `clear_to_go` returns `true`.
Leave(d) ==
    /\ ph[d] \in ParkedPhases /\ w[d] = "done"
    /\ ph' = [ph EXCEPT ![d] = IF ph[d] = "cgsw" THEN "open" ELSE "reacq"]
    /\ w' = [w EXCEPT ![d] = "none"]
    /\ held' = [held EXCEPT ![d] = FALSE]
    /\ seen' = [seen EXCEPT ![d] = 0]
    /\ UNCHANGED <<gateVars, limVars, now, wat, fq, dr, buf, act, partial, reads, cx,
                   oph, free, acts, ghostVars>>

\* ---- The read, the limiter ----

\* A read takes the buffered article and schedules the read-ahead fetch.
ReadTake(d) ==
    /\ ph[d] = "read" /\ ~cx[d]
    /\ buf[d] /\ reads[d] < MaxReads
    /\ buf' = [buf EXCEPT ![d] = FALSE]
    /\ fq' = [fq EXCEPT ![d] = IF fq[d] = "none" THEN "wait" ELSE fq[d]]
    /\ reads' = [reads EXCEPT ![d] = @ + 1]
    /\ ph' = [ph EXCEPT ![d] = "charge"]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, dr, act, held, partial, cx,
                   oph, free, acts, ghostVars>>

\* A read with nothing buffered and nothing fetching starts its fetch.
ReadFetch(d) ==
    /\ ph[d] = "read" /\ ~cx[d]
    /\ ~buf[d] /\ fq[d] = "none" /\ reads[d] < MaxReads
    /\ fq' = [fq EXCEPT ![d] = "wait"]
    /\ UNCHANGED <<gateVars, limVars, now, ph, w, seen, wat, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, ghostVars>>

\* The read returns 0: the file is complete. The activity, the partial file and the
\* reader (its fetches) go.
ReadEof(d) ==
    /\ ph[d] = "read" /\ ~cx[d]
    /\ reads[d] = MaxReads
    /\ ph' = [ph EXCEPT ![d] = "done"]
    /\ act' = [act EXCEPT ![d] = FALSE]
    /\ acts' = [acts EXCEPT ![Owner[d]] = @ - 1]
    /\ partial' = [partial EXCEPT ![d] = FALSE]
    /\ dr' = [dr EXCEPT ![d] = IF fq[d] = "hold" THEN @ + 1 ELSE @]
    /\ fq' = [fq EXCEPT ![d] = "none"]
    /\ buf' = [buf EXCEPT ![d] = FALSE]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, held, reads, cx, oph, free,
                   ghostVars>>

\* `limiter.charge`: with no limit it returns at once.
Charge(d) ==
    /\ ph[d] = "charge" /\ ~cx[d]
    /\ ph' = [ph EXCEPT ![d] = IF lim[LimOf(d)] THEN "throttled" ELSE "top"]
    /\ paced' = (paced \/ (lim[LimOf(d)] /\ ~lim[Owner[d]]))
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, bad, stray>>

\* The debt is paid, or the limit went (`changes.changed()`).
Unthrottle(d) ==
    /\ ph[d] = "throttled"
    /\ ph' = [ph EXCEPT ![d] = "top"]
    /\ UNCHANGED <<gateVars, limVars, now, w, seen, wat, fq, dr, buf, act, held,
                   partial, reads, cx, oph, free, acts, ghostVars>>

\* A await of the download saw the token fired: `wait_open`, the read and `charge` are
\* inside `run_until_cancelled`. `Parked`, the activity and the reader drop on the way
\* out; the partial file stays, kept to a checkpoint.
CancelExit(d) ==
    /\ ph[d] \in {"cgsw", "cglw", "read", "charge", "throttled"} /\ cx[d]
    /\ ph' = [ph EXCEPT ![d] = "cancelled"]
    /\ w' = [w EXCEPT ![d] = "none"]
    /\ held' = [held EXCEPT ![d] = FALSE]
    /\ acts' = IF act[d] THEN [acts EXCEPT ![Owner[d]] = @ - 1] ELSE acts
    /\ act' = [act EXCEPT ![d] = FALSE]
    /\ dr' = [dr EXCEPT ![d] = IF fq[d] = "hold" THEN @ + 1 ELSE @]
    /\ fq' = [fq EXCEPT ![d] = "none"]
    /\ buf' = [buf EXCEPT ![d] = FALSE]
    /\ seen' = [seen EXCEPT ![d] = 0]
    /\ wat' = [wat EXCEPT ![d] = 0]
    /\ UNCHANGED <<gateVars, limVars, now, partial, reads, cx, oph, free, ghostVars>>

\* ---- The request slots of each downloader's client ----

\* A fetch of the download queue gets a slot of its downloader's client: a stream
\* waiting there is more urgent, and the queue never holds the last slots.
Acquire(d) ==
    /\ fq[d] = "wait"
    /\ free[Owner[d]] > 0
    /\ ~StreamWaiting(Owner[d])
    /\ DlHeld(Owner[d]) < QueueCap
    /\ fq' = [fq EXCEPT ![d] = "hold"]
    /\ free' = [free EXCEPT ![Owner[d]] = @ - 1]
    /\ UNCHANGED <<gateVars, limVars, now, ph, w, seen, wat, dr, buf, act, held,
                   partial, reads, cx, oph, acts, ghostVars>>

\* The request finishes: its article is buffered. With ParkReleases = FALSE it waits for
\* the gate while the download is at it.
Complete(d) ==
    /\ fq[d] = "hold"
    /\ ParkReleases \/ ph[d] \notin {"rel2", "cgl", "cglw"}
    /\ fq' = [fq EXCEPT ![d] = "none"]
    /\ buf' = [buf EXCEPT ![d] = TRUE]
    /\ free' = [free EXCEPT ![Owner[d]] = @ + 1]
    /\ UNCHANGED <<gateVars, limVars, now, ph, w, seen, wat, dr, act, held, partial,
                   reads, cx, oph, acts, ghostVars>>

\* A fetch that was let go of finishes in the background and returns its slot.
Drain(d) ==
    /\ dr[d] > 0
    /\ dr' = [dr EXCEPT ![d] = @ - 1]
    /\ free' = [free EXCEPT ![Owner[d]] = @ + 1]
    /\ UNCHANGED <<gateVars, limVars, now, ph, w, seen, wat, fq, buf, act, held,
                   partial, reads, cx, oph, acts, ghostVars>>

\* ---- Streams and health checks: a slot of their downloader's client, nothing else ----

OWant(o) ==
    /\ oph[o] = "idle"
    /\ oph' = [oph EXCEPT ![o] = "want"]
    /\ UNCHANGED <<gateVars, limVars, now, dlVars, free, acts, ghostVars>>

OAcquire(o) ==
    /\ oph[o] = "want"
    /\ free[Owner[o]] > 0
    /\ o \in Checks =>
           /\ ~StreamWaiting(Owner[o])
           /\ ~(\E d \in Downloads : Owner[d] = Owner[o] /\ fq[d] = "wait"
                                     /\ DlHeld(Owner[o]) < QueueCap)
    /\ oph' = [oph EXCEPT ![o] = "hold"]
    /\ free' = [free EXCEPT ![Owner[o]] = @ - 1]
    /\ UNCHANGED <<gateVars, limVars, now, dlVars, acts, ghostVars>>

ORelease(o) ==
    /\ oph[o] = "hold"
    /\ oph' = [oph EXCEPT ![o] = "fin"]
    /\ free' = [free EXCEPT ![Owner[o]] = @ + 1]
    /\ UNCHANGED <<gateVars, limVars, now, dlVars, acts, ghostVars>>

Next ==
    \/ \E k \in Downloaders :
           \/ SetPause(k, "none", 0) \/ SetPause(k, "indef", 0)
           \/ \E at \in 0..MaxTime : SetPause(k, "timed", at)
           \/ SetLimit(k, TRUE) \/ SetLimit(k, FALSE)
    \/ Tick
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

\* A wait returns only when no pause is in force on its gate: a timed pause does not
\* resume early, and a pause set after an older timer was armed is waited out.
ReleasedOnlyWhenOpen == ~bad

\* Pausing one downloader never parks another downloader's work: a download starts to
\* wait for a pause (`clear_to_go` parks, or the loop top lets go of its read-ahead)
\* only when its own downloader is paused.
PauseParksOnlyItsOwn == ~stray

\* A downloader's speed limit never paces another's downloads: `charge` waits only
\* when the download's own downloader has a limit.
LimitPacesOnlyItsOwn == ~paced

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

\* Every slot of a downloader's client is free, held by a fetch of one of its downloads,
\* or held by one of its streams or checks.
SlotsConserved ==
    \A k \in Downloaders :
        free[k] + DlHeld(k) + Cardinality({o \in Others : Owner[o] = k /\ oph[o] = "hold"})
            = MaxConn

\* The count of a downloader's `Signals::downloads` is its downloads that run.
ActivityCounted ==
    \A k \in Downloaders : acts[k] = Cardinality({d \in Downloads : Owner[d] = k /\ act[d]})

\* `held` and `Gate::parked` agree with where the download is.
HeldMatchesWait ==
    \A d \in Downloads :
        /\ held[d] = (w[d] # "none")
        /\ (ph[d] \in ParkedPhases) = (w[d] # "none")

\* A cancelled or finished download keeps no slot of its own, no activity and no wait;
\* a finished one no partial file (a cancelled one keeps its partial for the next start,
\* or for `remove` to delete). A fetch that finishes in the background still counts in
\* `dr`.
FinishedHoldsNothing ==
    \A d \in Downloads :
        ph[d] \in Finished =>
            (~act[d] /\ ~held[d] /\ w[d] = "none"
             /\ fq[d] = "none" /\ ~buf[d]
             /\ (ph[d] = "done" => ~partial[d]))

\* ---- Liveness ----

\* Once its own downloader's pause is over for good (resumed by hand, or a timed one
\* that ran out), a download does not stay parked, whatever the other downloaders do.
NoneParkedForever ==
    \A d \in Downloads :
        (<>[](~PausedK(Owner[d]))) => [](w[d] # "none" => <>(w[d] = "none"))

\* ... and it finishes, throttled or not.
AllFinishOnceOpen ==
    \A d \in Downloads :
        (<>[](~PausedK(Owner[d]))) => <>(ph[d] \in Finished)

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
