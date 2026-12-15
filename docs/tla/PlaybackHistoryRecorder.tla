---------------------- MODULE PlaybackHistoryRecorder ----------------------
(***************************************************************************)
(* The playback history recorder (`crates/playback/src/history/`) and the  *)
(* session registry it follows (`crates/playback/src/sessions.rs`).        *)
(*                                                                         *)
(* Sessions 1..N belong to one user, one title and one client, and open in *)
(* id order (so a later session's start reading can end an earlier one,    *)
(* `later_start`). What happens to them:                                   *)
(*                                                                         *)
(*   - `StartSessions::open` (`src/server/playback.rs`): `Registry::start`, *)
(*     then `Recorder::opened`, which reads the saved position, writes the *)
(*     row (the write can fail: the entry stays `dirty`) and inserts the   *)
(*     tracked entry.                                                      *)
(*   - A `/video/` request (`src/server/video.rs`): it reads the clock,    *)
(*     `Registry::touch`es with that time, and its body adds bytes         *)
(*     (`Registry::add_bytes`) later, even after the link expired, as long *)
(*     as it ends within `GRACE_MS` of the expiry (the model's Clock does  *)
(*     not pass the grace while a request is in flight).                   *)
(*   - The player saves its position (`watch_progress`), which no media    *)
(*     request sees, and stops the session (`Registry::stop`: the link     *)
(*     expires now).                                                       *)
(*   - `sweep` drops an expired session from the registry, but a followed  *)
(*     registry only after `states` read it as `Over` (`final_read`).      *)
(*   - `Recorder::tick`, in the phases the code has between its awaits:    *)
(*     `Registry::states(now)` (a session expired for `GRACE_MS` is `Over` *)
(*     and marked read); the decisions under the `tracked` lock            *)
(*     (`logic::step`, `logic::advance`, forget, `later_start`, the end    *)
(*     reason); one progress read per row that updates, closes or          *)
(*     refreshes; the close values (the later session is looked up again   *)
(*     then) and the list of dirty rows with their `version`; one          *)
(*     `Store::save` per row (it can fail), which clears `dirty` only when *)
(*     the version did not move.                                           *)
(*   - A crash loses the registry and the tracked map. At the next start   *)
(*     `Recorder::close_left_open` lists the stored open rows, tracks them *)
(*     as `left_open` and runs a first pass before any session opens; a    *)
(*     failed write is retried by the passes that follow.                  *)
(*                                                                         *)
(* Not modelled: a failed `open_rows` listing (close_left_open returns the *)
(* error and the rows stay open until the next start).                     *)
(*                                                                         *)
(* Time is whole steps of the clock: one step is about one recorder pass   *)
(* (`INTERVAL`, 30 s). A row's fields are the stored columns the recorder  *)
(* moves; `watch` is `logic::watch_ms`, `why` is `end_reason`, `sr` is the *)
(* start reading (`start_saved_*`). `completed` and the duration are left  *)
(* out: they do not change what the recorder writes or forgets (the Rust   *)
(* property tests `prop_*` in `history/logic/tests/props.rs` check them).  *)
(*                                                                         *)
(* `Break` selects a broken variant of the code, to show that each         *)
(* property can fail (check.sh runs them; "none" is the real code).        *)
(***************************************************************************)
EXTENDS Integers, FiniteSets

CONSTANTS
    N,           \* sessions 1..N
    Active,      \* the sessions whose player sends media requests, saves positions and stops
    MaxTime,     \* the clock runs 0..MaxTime
    TTLs,        \* the link lifetimes a session can get (`playback_ttl` can change at run time)
    DropGap,     \* `Registry` drop gap: no request for this long -> Dropped
    Grace,       \* `GRACE_MS`: an expired session is Over this long after the expiry
    MaxBytes,    \* requests per session (each body adds one byte)
    MaxPos,      \* the highest saved position
    MaxFails,    \* failed DB writes, in all
    MaxCrashes,  \* crashes, in all
    Break        \* "none" (the code) or a broken variant, see Step / Advance / TickWrite

Sess == 1..N
NULL == -1
Max(a, b) == IF a >= b THEN a ELSE b
Min(a, b) == IF a <= b THEN a ELSE b

Reasons == {"", "stopped", "idle", "expired", "replaced", "crashed"}

\* A `watch_progress` read; NoReading is "no row" (`None`).
NoReading == [pos |-> -1, at |-> -1]
Readings == {NoReading} \cup [pos: 0..MaxPos, at: 0..MaxTime]

\* A `playback_history` row (`logic::Row`, the fields the recorder moves).
Rows == [started: 0..MaxTime, last: 0..MaxTime, ended: {NULL} \cup 0..MaxTime,
         bytes: 0..MaxBytes, spos: 0..MaxPos, epos: 0..MaxPos, watch: 0..Max(MaxTime, MaxPos),
         why: Reasons, sr: Readings]
ZeroRow == [started |-> 0, last |-> 0, ended |-> NULL, bytes |-> 0,
            spos |-> 0, epos |-> 0, watch |-> 0, why |-> "", sr |-> NoReading]

\* What `Registry::states` said about a session (`logic::Seen`); NoSeen: the
\* registry no longer holds it, which the code reads as Over.
NoSeen == [has |-> FALSE, last |-> 0, bytes |-> 0, live |-> "Over", stopped |-> FALSE]
\* `later_start`: none, or the start reading of the next tracked session.
NoLater == [has |-> FALSE, r |-> NoReading]
NoClosing == [is |-> FALSE, kind |-> "", why |-> "", later |-> NoLater, read |-> FALSE,
              cur |-> NoReading]
NoTracked == [in |-> FALSE, row |-> ZeroRow, dirty |-> FALSE, moved |-> FALSE, left |-> FALSE]
NoWrite == [pending |-> FALSE, row |-> ZeroRow]


VARIABLES
    now,       \* the clock
    opc,       \* [Sess -> "new" | "registered" | "read" | "done" | "lost"]: StartSessions::open
    exp,       \* [Sess -> the link's expires_at]
    st,        \* [Sess -> started_at] (Registry::start and history_row take the same `now`)
    reg,       \* [Sess -> [in, last, bytes, stopped, fr]]: the Registry's session (`fr`: final_read)
    req,       \* [Sess -> [ph: "none" | "touch" | "body", at]]: one /video/ request in flight
    prog,      \* the user's watch_progress row for the title (a Reading)
    startR,    \* [Sess -> the Reading `opened` read]
    tr,        \* [Sess -> Tracked]: Recorder.tracked; `moved` = version moved since the write list
    db,        \* [Sess -> [in, row]]: playback_history
    tpc,       \* tick phase: "idle" | "decide" | "read" | "write"
    seen,      \* [Sess -> Seen]: the states() snapshot of the running pass
    closing,   \* [Sess -> Closing]: rows whose end values the pass reads
    writes,    \* [Sess -> [pending, row]]: the pass's write list
    up,        \* the process serves (FALSE between a crash and the end of the first pass)
    spc,       \* start-up: "run" | "list" | "tick"
    fails,     \* failed writes so far
    crashes,   \* crashes so far
    \* ghosts, for the properties only
    gone,      \* [Sess -> BOOLEAN]: the recorder forgot the session (not by a crash)
    final,     \* [Sess -> the row as the recorder last held it when it forgot it]
    known,     \* [Sess -> [last, bytes]]: the most the registry counted since the last crash
    saved      \* [Sess -> the highest position its player saved before the link expired]

vars == <<now, opc, exp, st, reg, req, prog, startR, tr, db, tpc, seen, closing,
          writes, up, spc, fails, crashes, gone, final, known, saved>>

-----------------------------------------------------------------------------
(* The rules of `history/logic.rs`.                                         *)

StartPosition(r) == IF r.pos >= 0 THEN r.pos ELSE 0

\* logic::watch_ms. Broken variant "watch_no_cap" drops the wall-clock cap.
WatchMs(spos, epos, started, last) ==
    IF Break = "watch_no_cap" THEN Max(0, epos - spos)
    ELSE Min(Max(0, epos - spos), Max(0, last - started))

\* logic::end_reading
EndReading(started, later, current) ==
    LET r == IF later.has THEN later.r ELSE current
    IN IF r.pos >= 0 /\ r.at >= started THEN r ELSE NoReading

\* logic::measure. Broken variant "measure_no_max" takes the reading's time as is.
Measure(row, end) ==
    LET last == IF end.pos < 0 THEN row.last
                ELSE IF Break = "measure_no_max" THEN end.at ELSE Max(row.last, end.at)
        epos == IF end.pos >= 0 THEN end.pos ELSE row.spos
    IN [row EXCEPT !.last = last, !.epos = epos,
                   !.watch = WatchMs(row.spos, epos, row.started, last)]

\* logic::close. Broken variant "close_no_reason" leaves the reason empty.
Close(row, end, why) ==
    LET m == Measure(row, end)
    IN [m EXCEPT !.ended = m.last, !.why = IF Break = "close_no_reason" THEN "" ELSE why]

\* logic::refresh: a closed row closes again with a reading not older than its
\* last request or save, with the same reason.
Refresh(row, end) ==
    IF row.ended # NULL /\ end.pos >= 0 /\ end.at >= row.last
        THEN Close(row, end, row.why) ELSE row

\* logic::end_reason, in its order. `replaced`: a later session of the title is tracked.
EndReason(sn, left, replaced) ==
    IF sn.has /\ sn.stopped THEN "stopped"
    ELSE IF left THEN "crashed"
    ELSE IF replaced THEN "replaced"
    ELSE IF sn.has /\ sn.live = "Dropped" THEN "idle"
    ELSE "expired"

\* logic::step. Broken variants: "forget_open" forgets an open row whose link
\* expired instead of closing it; "forget_early" forgets a closed row the
\* registry still holds once its link expired; "no_close_newer" drops the
\* closed-and-newer arm; "no_refresh" drops the refresh arm.
Step(row, sn) ==
    LET open  == row.ended = NULL
        newer == sn.has /\ (sn.last > row.last \/ sn.bytes > row.bytes)
        live  == sn.live
    IN CASE open /\ live = "Live" /\ newer -> "Update"
         [] open /\ live = "Live" -> "Keep"
         [] open -> IF Break = "forget_open" /\ live \in {"Expired", "Over"}
                      THEN "Forget" ELSE "Close"
         [] live = "Live" -> "Reopen"
         [] ~sn.has -> "Forget"
         [] newer /\ Break # "no_close_newer" -> "Close"
         [] Break = "forget_early" /\ live \in {"Expired", "Over"} -> "Forget"
         [] Break = "no_refresh" -> "Keep"
         [] OTHER -> "Refresh"

\* logic::advance. Broken variant "reopen_keeps_reason" leaves the reason of a reopened row.
Advance(row, sn, stp) ==
    [row EXCEPT
        !.last  = IF ~sn.has THEN row.last ELSE Max(row.last, sn.last),
        !.bytes = IF sn.has THEN Max(row.bytes, sn.bytes) ELSE row.bytes,
        !.ended = IF stp = "Reopen" THEN NULL ELSE row.ended,
        !.why   = IF stp = "Reopen" /\ Break # "reopen_keeps_reason" THEN "" ELSE row.why]

\* Registry::states: Over, Expired, Dropped or Live at `now`.
Liveness(s) ==
    IF now >= exp[s] + Grace THEN "Over"
    ELSE IF now >= exp[s] THEN "Expired"
    ELSE IF now - reg[s].last >= DropGap THEN "Dropped"
    ELSE "Live"

-----------------------------------------------------------------------------
Init ==
    /\ now = 0
    /\ opc = [s \in Sess |-> "new"]
    /\ exp = [s \in Sess |-> 0]
    /\ st = [s \in Sess |-> 0]
    /\ reg = [s \in Sess |-> [in |-> FALSE, last |-> 0, bytes |-> 0, stopped |-> FALSE,
                              fr |-> FALSE]]
    /\ req = [s \in Sess |-> [ph |-> "none", at |-> 0]]
    /\ prog = NoReading
    /\ startR = [s \in Sess |-> NoReading]
    /\ tr = [s \in Sess |-> NoTracked]
    /\ db = [s \in Sess |-> [in |-> FALSE, row |-> ZeroRow]]
    /\ tpc = "idle"
    /\ seen = [s \in Sess |-> NoSeen]
    /\ closing = [s \in Sess |-> NoClosing]
    /\ writes = [s \in Sess |-> NoWrite]
    /\ up = TRUE
    /\ spc = "run"
    /\ fails = 0
    /\ crashes = 0
    /\ gone = [s \in Sess |-> FALSE]
    /\ final = [s \in Sess |-> ZeroRow]
    /\ known = [s \in Sess |-> [last |-> 0, bytes |-> 0]]
    /\ saved = [s \in Sess |-> -1]

TickVars == <<tpc, seen, closing, writes>>
Ghosts == <<gone, final, known, saved>>

\* The clock moves on. A request in flight ends within the grace of its link's
\* expiry (the code does not count a body that streams longer).
Clock ==
    /\ now < MaxTime
    /\ \A s \in Sess : req[s].ph = "none" \/ now + 1 < exp[s] + Grace
    /\ now' = now + 1
    /\ UNCHANGED <<opc, exp, st, reg, req, prog, startR, tr, db, TickVars, up, spc,
                   fails, crashes, Ghosts>>

(* --- StartSessions::open ------------------------------------------------ *)

\* Registry::start. Every link expires, and passes its grace, within the model's time.
OpenRegister(s) ==
    /\ up
    /\ opc[s] = "new"
    /\ \A t \in Sess : t < s => opc[t] # "new"
    /\ \E ttl \in TTLs :
        /\ now + ttl + Grace <= MaxTime
        /\ exp' = [exp EXCEPT ![s] = now + ttl]
    /\ reg' = [reg EXCEPT ![s] = [in |-> TRUE, last |-> now, bytes |-> 0, stopped |-> FALSE,
                                  fr |-> FALSE]]
    /\ known' = [known EXCEPT ![s] = [last |-> now, bytes |-> 0]]
    /\ opc' = [opc EXCEPT ![s] = "registered"]
    /\ st' = [st EXCEPT ![s] = now]
    /\ UNCHANGED <<now, req, prog, startR, tr, db, TickVars, up, spc, fails, crashes,
                   gone, final, saved>>

\* Recorder::opened reads the saved position.
OpenRead(s) ==
    /\ opc[s] = "registered"
    /\ startR' = [startR EXCEPT ![s] = prog]
    /\ opc' = [opc EXCEPT ![s] = "read"]
    /\ UNCHANGED <<now, exp, st, reg, req, prog, tr, db, TickVars, up, spc, fails, crashes,
                   Ghosts>>

\* Recorder::opened writes the row (ok or failed) and inserts the tracked entry.
OpenSave(s) ==
    LET started == st[s]
        row == [ZeroRow EXCEPT !.started = started, !.last = started,
                               !.spos = StartPosition(startR[s]),
                               !.epos = StartPosition(startR[s]),
                               !.sr = startR[s]]
        entry(dirty) == [in |-> TRUE, row |-> row, dirty |-> dirty, moved |-> TRUE,
                         left |-> FALSE]
    IN /\ opc[s] = "read"
       /\ opc' = [opc EXCEPT ![s] = "done"]
       /\ \/ /\ db' = [db EXCEPT ![s] = [in |-> TRUE, row |-> row]]
             /\ tr' = [tr EXCEPT ![s] = entry(FALSE)]
             /\ UNCHANGED fails
          \/ /\ fails < MaxFails
             /\ fails' = fails + 1
             /\ tr' = [tr EXCEPT ![s] = entry(TRUE)]
             /\ UNCHANGED db
       /\ UNCHANGED <<now, exp, st, reg, req, prog, startR, TickVars, up, spc, crashes,
                      Ghosts>>

(* --- /video/ requests, progress saves, stop, sweep ----------------------- *)

\* VideoMount::handle reads the clock; the signer accepts the link before it expires.
RequestBegin(s) ==
    /\ s \in Active
    /\ opc[s] = "done"
    /\ reg[s].in
    /\ req[s].ph = "none"
    /\ now < exp[s]
    /\ known[s].bytes < MaxBytes
    /\ req' = [req EXCEPT ![s] = [ph |-> "touch", at |-> now]]
    /\ UNCHANGED <<now, opc, exp, st, reg, prog, startR, tr, db, TickVars, up, spc, fails,
                   crashes, Ghosts>>

\* Registry::touch(id, the request's time): unknown ids and expired links are ignored.
RequestTouch(s) ==
    /\ req[s].ph = "touch"
    /\ IF reg[s].in /\ req[s].at < exp[s]
         THEN /\ reg' = [reg EXCEPT ![s].last = req[s].at]
              /\ known' = [known EXCEPT ![s].last = Max(known[s].last, req[s].at)]
         ELSE UNCHANGED <<reg, known>>
    /\ req' = [req EXCEPT ![s].ph = "body"]
    /\ UNCHANGED <<now, opc, exp, st, prog, startR, tr, db, TickVars, up, spc, fails,
                   crashes, gone, final, saved>>

\* The body's bytes: Registry::add_bytes does not look at the expiry, but a
\* session `states` read as Over (`final_read`) takes no more.
RequestBody(s) ==
    /\ req[s].ph = "body"
    /\ IF reg[s].in /\ ~reg[s].fr
         THEN /\ reg' = [reg EXCEPT ![s].bytes = @ + 1]
              /\ known' = [known EXCEPT ![s].bytes = Max(@, reg[s].bytes + 1)]
         ELSE UNCHANGED <<reg, known>>
    /\ req' = [req EXCEPT ![s] = [ph |-> "none", at |-> 0]]
    /\ UNCHANGED <<now, opc, exp, st, prog, startR, tr, db, TickVars, up, spc, fails,
                   crashes, gone, final, saved>>

\* The player of `s` saves a later position (progress::Store::upsert).
SaveProgress(s) ==
    /\ s \in Active
    /\ opc[s] = "done"
    /\ prog.pos < MaxPos
    /\ prog' = [pos |-> prog.pos + 1, at |-> now]
    \* A save counts for the ghost while the registry holds the session: a
    \* crash ends it (its player has no session any more).
    /\ saved' = [saved EXCEPT ![s] = IF reg[s].in /\ now < exp[s] THEN prog.pos + 1 ELSE @]
    /\ UNCHANGED <<now, opc, exp, st, reg, req, startR, tr, db, TickVars, up, spc, fails,
                   crashes, gone, final, known>>

\* Registry::stop: the link expires now.
Stop(s) ==
    /\ s \in Active
    /\ reg[s].in
    /\ ~reg[s].stopped
    /\ reg' = [reg EXCEPT ![s].stopped = TRUE]
    /\ exp' = [exp EXCEPT ![s] = Min(@, now)]
    /\ UNCHANGED <<now, opc, st, req, prog, startR, tr, db, TickVars, up, spc, fails,
                   crashes, Ghosts>>

\* sweep: an expired session leaves the registry; a followed registry keeps it
\* until `states` read it as Over. Broken variant "sweep_unfollowed" is the
\* registry without a recorder.
Sweep(s) ==
    /\ reg[s].in
    /\ now >= exp[s]
    /\ reg[s].fr \/ Break = "sweep_unfollowed"
    /\ reg' = [reg EXCEPT ![s].in = FALSE]
    /\ UNCHANGED <<now, opc, exp, st, req, prog, startR, tr, db, TickVars, up, spc, fails,
                   crashes, Ghosts>>

(* --- Recorder::tick ------------------------------------------------------ *)

\* The registry still holds the session after the sweep at the start of `states`.
Held(s) == reg[s].in /\ ~(now >= exp[s] /\ (reg[s].fr \/ Break = "sweep_unfollowed"))

\* registry.states(now): a session that is Over is marked read.
TickSnapshot ==
    /\ up \/ spc = "tick"
    /\ tpc = "idle"
    \* `states` sweeps first: a session read as Over by an earlier pass goes now.
    /\ seen' = [s \in Sess |->
                  IF Held(s)
                    THEN [has |-> TRUE, last |-> reg[s].last, bytes |-> reg[s].bytes,
                          live |-> Liveness(s), stopped |-> reg[s].stopped]
                    ELSE NoSeen]
    /\ reg' = [s \in Sess |-> IF ~Held(s) THEN [reg[s] EXCEPT !.in = FALSE]
                              ELSE IF Liveness(s) = "Over"
                                THEN [reg[s] EXCEPT !.fr = TRUE] ELSE reg[s]]
    /\ tpc' = "decide"
    /\ UNCHANGED <<now, opc, exp, st, req, prog, startR, tr, db, closing, writes, up, spc,
                   fails, crashes, Ghosts>>

StepOf(s) == Step(tr[s].row, seen[s])
\* Broken variant "forget_dirty": a dirty row is forgotten too.
Forgets(s) == tr[s].in /\ StepOf(s) = "Forget" /\ (~tr[s].dirty \/ Break = "forget_dirty")
Changes(s) == tr[s].in /\ StepOf(s) \in {"Reopen", "Update", "Close"}
Reads(s) == tr[s].in /\ StepOf(s) \in {"Update", "Close", "Refresh"}

\* later_start over the tracked map: the earliest tracked session of the title
\* that started after `s` (ties by id).
LaterStart(m, s) ==
    LET after == {t \in Sess : m[t].in /\ m[t].row.started > m[s].row.started}
    IN IF after = {} THEN NoLater
       ELSE LET first == CHOOSE t \in after :
                            \A u \in after : \/ m[t].row.started < m[u].row.started
                                             \/ (m[t].row.started = m[u].row.started /\ t <= u)
            IN [has |-> TRUE, r |-> m[first].row.sr]

\* The decisions, under the lock. The later session and the reason are taken
\* before the forgets leave the map.
TickDecide ==
    /\ tpc = "decide"
    /\ tr' = [s \in Sess |->
                IF Forgets(s) THEN NoTracked
                ELSE IF Changes(s)
                  THEN [tr[s] EXCEPT !.row = Advance(tr[s].row, seen[s], StepOf(s)),
                                     !.dirty = TRUE, !.moved = TRUE]
                  ELSE tr[s]]
    /\ closing' = [s \in Sess |->
                     IF Reads(s)
                       THEN [is |-> TRUE, kind |-> StepOf(s),
                             why |-> IF StepOf(s) = "Close"
                                       THEN EndReason(seen[s], tr[s].left,
                                                      LaterStart(tr, s).has)
                                       ELSE "",
                             later |-> LaterStart(tr, s), read |-> FALSE, cur |-> NoReading]
                       ELSE NoClosing]
    /\ gone' = [s \in Sess |-> gone[s] \/ Forgets(s)]
    /\ final' = [s \in Sess |-> IF Forgets(s) THEN tr[s].row ELSE final[s]]
    /\ tpc' = "read"
    /\ UNCHANGED <<now, opc, exp, st, reg, req, prog, startR, db, seen, writes, up, spc,
                   fails, crashes, known, saved>>

\* One progress read, off the lock: not needed when a later session ends the row.
TickRead(s) ==
    /\ tpc = "read"
    /\ closing[s].is /\ ~closing[s].read
    /\ closing' = [closing EXCEPT ![s].read = TRUE,
                     ![s].cur = IF closing[s].later.has THEN NoReading ELSE prog]
    /\ UNCHANGED <<now, opc, exp, st, reg, req, prog, startR, tr, db, tpc, seen, writes, up, spc,
                   fails, crashes, Ghosts>>

\* The close values, then the write list (row and version), under the lock. A
\* session of the title that opened during the reads ends the row too.
TickApply ==
    /\ tpc = "read"
    /\ \A s \in Sess : closing[s].is => closing[s].read
    /\ LET later(s) == IF closing[s].later.has THEN closing[s].later ELSE LaterStart(tr, s)
           end(s)   == EndReading(tr[s].row.started, later(s), closing[s].cur)
           newRow(s) == CASE closing[s].kind = "Close" -> Close(tr[s].row, end(s), closing[s].why)
                          [] closing[s].kind = "Update" -> Measure(tr[s].row, end(s))
                          [] OTHER -> Refresh(tr[s].row, end(s))
           next == [s \in Sess |->
                      IF closing[s].is /\ tr[s].in
                        THEN [tr[s] EXCEPT
                                !.row = newRow(s),
                                !.dirty = IF closing[s].kind = "Refresh"
                                            THEN tr[s].dirty \/ newRow(s) # tr[s].row
                                            ELSE TRUE]
                        ELSE tr[s]]
       \* Broken variant "write_changed_only" lists only the rows this pass changed,
       \* so a row whose write failed waits for its next change.
       IN /\ writes' = [s \in Sess |->
                          IF next[s].in /\ next[s].dirty
                             /\ (Break # "write_changed_only" \/ next[s].moved
                                 \/ next[s].row # tr[s].row)
                            THEN [pending |-> TRUE, row |-> next[s].row]
                            ELSE NoWrite]
          \* The list holds each entry's version: from here `moved` says it changed.
          /\ tr' = [s \in Sess |-> [next[s] EXCEPT !.moved = FALSE]]
    /\ tpc' = "write"
    /\ UNCHANGED <<now, opc, exp, st, reg, req, prog, startR, db, seen, closing, up, spc,
                   fails, crashes, Ghosts>>

\* One Store::save. Broken variant "clean_on_failed_write" clears `dirty` on a failure.
TickWrite(s) ==
    /\ tpc = "write"
    /\ writes[s].pending
    /\ writes' = [writes EXCEPT ![s] = NoWrite]
    /\ \/ /\ db' = [db EXCEPT ![s] = [in |-> TRUE, row |-> writes[s].row]]
          /\ tr' = IF tr[s].in /\ ~tr[s].moved THEN [tr EXCEPT ![s].dirty = FALSE] ELSE tr
          /\ UNCHANGED fails
       \/ /\ fails < MaxFails
          /\ fails' = fails + 1
          /\ tr' = IF Break = "clean_on_failed_write" /\ tr[s].in
                     THEN [tr EXCEPT ![s].dirty = FALSE] ELSE tr
          /\ UNCHANGED db
    /\ UNCHANGED <<now, opc, exp, st, reg, req, prog, startR, tpc, seen, closing, up, spc,
                   crashes, Ghosts>>

\* The pass ends; the first pass after a crash lets the server serve.
TickDone ==
    /\ tpc = "write"
    /\ \A s \in Sess : ~writes[s].pending
    /\ tpc' = "idle"
    /\ seen' = [s \in Sess |-> NoSeen]
    /\ closing' = [s \in Sess |-> NoClosing]
    /\ spc' = "run"
    /\ up' = TRUE
    /\ UNCHANGED <<now, opc, exp, st, reg, req, prog, startR, tr, db, writes, fails,
                   crashes, Ghosts>>

(* --- crash and Recorder::close_left_open --------------------------------- *)

\* The process dies: the registry, the tracked map and any request in flight are
\* lost (so are the counts nobody stored: the ghost `known` falls back to the
\* stored row); an open that had not written its row never will.
Crash ==
    /\ crashes < MaxCrashes
    /\ crashes' = crashes + 1
    /\ up' = FALSE
    /\ spc' = "list"
    /\ reg' = [s \in Sess |-> [reg[s] EXCEPT !.in = FALSE]]
    /\ req' = [s \in Sess |-> [ph |-> "none", at |-> 0]]
    /\ tr' = [s \in Sess |-> NoTracked]
    /\ opc' = [s \in Sess |-> IF opc[s] \in {"registered", "read"} THEN "lost" ELSE opc[s]]
    /\ tpc' = "idle"
    /\ seen' = [s \in Sess |-> NoSeen]
    /\ closing' = [s \in Sess |-> NoClosing]
    /\ writes' = [s \in Sess |-> NoWrite]
    /\ known' = [s \in Sess |-> IF db[s].in
                                  THEN [last |-> db[s].row.last, bytes |-> db[s].row.bytes]
                                  ELSE [last |-> 0, bytes |-> 0]]
    /\ UNCHANGED <<now, exp, st, prog, startR, db, fails, gone, final, saved>>

\* Recorder::close_left_open: Store::open_rows, then the rows join the tracked
\* map as `left_open` (broken variant "startup_untracked": they do not) and a
\* first pass runs before any session opens.
StartupList ==
    /\ spc = "list"
    /\ tr' = [s \in Sess |->
                IF db[s].in /\ db[s].row.ended = NULL /\ Break # "startup_untracked"
                  THEN [in |-> TRUE, row |-> db[s].row, dirty |-> FALSE, moved |-> FALSE,
                        left |-> TRUE]
                  ELSE NoTracked]
    /\ spc' = "tick"
    /\ UNCHANGED <<now, opc, exp, st, reg, req, prog, startR, db, TickVars, up, fails,
                   crashes, Ghosts>>

-----------------------------------------------------------------------------
Next ==
    \/ Clock
    \/ \E s \in Sess :
          \/ OpenRegister(s) \/ OpenRead(s) \/ OpenSave(s)
          \/ RequestBegin(s) \/ RequestTouch(s) \/ RequestBody(s)
          \/ SaveProgress(s) \/ Stop(s) \/ Sweep(s)
          \/ TickRead(s) \/ TickWrite(s)
    \/ TickSnapshot \/ TickDecide \/ TickApply \/ TickDone
    \/ Crash \/ StartupList

\* The recorder, the open calls, the requests and the clock keep going; the
\* user, the sweep and crashes are free.
Fairness ==
    /\ WF_vars(Clock)
    /\ WF_vars(TickSnapshot) /\ WF_vars(TickDecide) /\ WF_vars(TickApply) /\ WF_vars(TickDone)
    /\ WF_vars(StartupList)
    /\ \A s \in Sess :
          /\ WF_vars(OpenRead(s)) /\ WF_vars(OpenSave(s))
          /\ WF_vars(RequestTouch(s)) /\ WF_vars(RequestBody(s))
          /\ WF_vars(TickRead(s)) /\ WF_vars(TickWrite(s))

Spec == Init /\ [][Next]_vars /\ Fairness

-----------------------------------------------------------------------------
(* Properties.                                                              *)

TypeOK ==
    /\ now \in 0..MaxTime
    /\ opc \in [Sess -> {"new", "registered", "read", "done", "lost"}]
    /\ prog \in Readings
    /\ \A s \in Sess : tr[s].in => tr[s].row \in Rows
    /\ \A s \in Sess : db[s].in => db[s].row \in Rows
    /\ tpc \in {"idle", "decide", "read", "write"}
    /\ spc \in {"run", "list", "tick"}
    /\ fails \in 0..MaxFails
    /\ crashes \in 0..MaxCrashes

\* A closed stored row: ended_at = last_seen_at >= started_at, and
\* 0 <= watch_ms <= ended_at - started_at.
ClosedRowBounds ==
    \A s \in Sess : db[s].in /\ db[s].row.ended # NULL =>
        /\ db[s].row.ended = db[s].row.last
        /\ db[s].row.started <= db[s].row.ended
        /\ 0 <= db[s].row.watch
        /\ db[s].row.watch <= db[s].row.ended - db[s].row.started

\* A row has an end reason exactly when it is closed, and "crashed" only after a crash.
ClosedRowHasReason ==
    \A s \in Sess : db[s].in =>
        /\ (db[s].row.ended = NULL) = (db[s].row.why = "")
        /\ db[s].row.why = "crashed" => crashes > 0

\* A tracked entry that is not dirty is what the table holds.
CleanMeansStored ==
    \A s \in Sess : tr[s].in /\ ~tr[s].dirty => db[s].in /\ db[s].row = tr[s].row

\* A forgotten session's stored row is closed and is the row the recorder last
\* held, for good.
ForgottenRowIsFinal ==
    \A s \in Sess : gone[s] => /\ db[s].in
                               /\ db[s].row = final[s]
                               /\ final[s].ended # NULL

\* A stored row never loses data: last_seen_at and bytes never go back.
StoredNeverGoesBack ==
    [][\A s \in Sess : db[s].in /\ db'[s].in =>
          /\ db'[s].row.last >= db[s].row.last
          /\ db'[s].row.bytes >= db[s].row.bytes]_vars

\* The recorder forgets (outside a crash) only a closed, clean row whose
\* session the registry no longer holds (so a pass read it as Over first).
ForgetsOnlyFinalRows ==
    [][\A s \in Sess : tr[s].in /\ ~tr'[s].in /\ crashes' = crashes =>
          /\ tr[s].row.ended # NULL
          /\ ~tr[s].dirty
          /\ ~seen[s].has]_vars

\* Every followed session ends: the recorder lets go of it (closed and final,
\* by ForgottenRowIsFinal), or a crash does.
TrackedRowsLetGo == \A s \in Sess : tr[s].in ~> ~tr[s].in

\* A write that failed is written later (or a crash takes the entry).
FailedWriteWrittenLater == \A s \in Sess : (tr[s].in /\ tr[s].dirty) ~> ~(tr[s].in /\ tr[s].dirty)

\* F1/F2. The final row holds every request time and byte the registry counted
\* for the session (since the last crash): the grace keeps the session in the
\* registry until a pass read its last interval.
FinalRowHasWhatTheRegistryCounted ==
    \A s \in Sess : gone[s] => /\ db[s].row.last >= known[s].last
                               /\ db[s].row.bytes >= known[s].bytes

\* F3. The final row's end position is at least the last position the
\* session's player saved before its link expired (no later session of the
\* title opened, so nothing else ends it): a closed row is refreshed.
FinalRowHasTheLastSave ==
    \A s \in Sess : gone[s] /\ (\A t \in Sess : t > s => opc[t] = "new") =>
        db[s].row.epos >= saved[s]

\* F4/F5. Every stored open row is closed in the end: the rows a crash left open
\* are tracked, and a failed write is retried.
EveryStoredRowCloses ==
    \A s \in Sess : (db[s].in /\ db[s].row.ended = NULL) ~> (db[s].row.ended # NULL)

=============================================================================
