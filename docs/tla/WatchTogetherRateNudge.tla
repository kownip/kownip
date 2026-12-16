---------------------- MODULE WatchTogetherRateNudge -----------------------
(***************************************************************************)
(* Client playback-rate nudging, landing, re-landing, solo-watcher drift   *)
(* prevention, paused-player recovery, and drift prompt state machine for  *)
(* kownip Watch Together.                                                  *)
(*                                                                         *)
(* Models kow/apps/app/src/watch-together/controller.ts (step, nudge,      *)
(* landing) and kow/apps/app/src/watch-together/driver.ts (Driver.runStep, *)
(* readStart, report).                                                     *)
(*                                                                         *)
(* Drift units: 1 unit = 10ms.                                             *)
(*   RATE_STOP = 2 (20ms), RATE_START = 10 (100ms), READY_TOL = 50 (500ms),*)
(*   NUDGE_LIMIT = 50 (500ms), HARD_SEEK = 200 (2000ms).                   *)
(***************************************************************************)
EXTENDS Naturals, Integers

DriftValues == {-250, -60, -15, -5, 0, 5, 15, 60, 250}
AvgNull == 999

Abs(x) == IF x < 0 THEN -x ELSE x

\* One discrete step closer to 0 for a given drift value when nudging
StepTowardZero(d) ==
    CASE d = 250  -> 60
      [] d = 60   -> 15
      [] d = 15   -> 5
      [] d = 5    -> 0
      [] d = -250 -> -60
      [] d = -60  -> -15
      [] d = -15  -> -5
      [] d = -5   -> 0
      [] OTHER    -> 0

\* Exponentially smoothed average (DRIFT_SMOOTH = 0.3), rounded to DriftValues bucket
SmoothAvg(prevAvg, d) ==
    IF prevAvg = AvgNull THEN d
    ELSE LET raw == (7 * prevAvg + 3 * d) \div 10
         IN IF raw >= 200 THEN 250
            ELSE IF raw >= 50 THEN 60
            ELSE IF raw >= 10 THEN 15
            ELSE IF raw >= 2 THEN 5
            ELSE IF raw > -2 THEN 0
            ELSE IF raw > -10 THEN -5
            ELSE IF raw > -50 THEN -15
            ELSE IF raw > -200 THEN -60
            ELSE -250

DesiredRate(d) ==
    IF d > 0 THEN "fast" ELSE IF d < 0 THEN "slow" ELSE "normal"

VARIABLES
    roomPhase,      \* "playing" | "paused" | "waiting" | "ended"
    gate,           \* "normal" | "joining" | "catch_up"
    solo,           \* BOOLEAN: this device is the sole playable watching member
    canRate,        \* BOOLEAN: rateOk && prefs.nudge && startCheck === null
    localPaused,    \* BOOLEAN
    rate,           \* "slow" | "normal" | "fast"
    drift,          \* DriftValues (expected - local; >0 means behind room)
    landing,        \* "none" | "seeking" | "played"
    relanded,       \* BOOLEAN
    relandCount,    \* 0..2 (checks NoDoubleReland)
    nudgeAvg,       \* DriftValues \cup {AvgNull}
    nudgeOver,      \* BOOLEAN: NUDGE_CONFIRM satisfied
    nudgeResting,   \* BOOLEAN: restUntil active
    nudgeNow,       \* BOOLEAN: Nudge.now
    promptOpen,     \* BOOLEAN: DriftPrompt open
    stayBase,       \* 0 | 250
    inSyncSent,     \* BOOLEAN
    keyEpoch,       \* 1..2 (models room key change)
    pausedMissed,   \* BOOLEAN: ControllerStep ran while playing+localPaused+no landing without recovering
    rateFlipped,    \* BOOLEAN: rate jumped directly between "fast" and "slow" without passing "normal"
    smallReland,    \* BOOLEAN: StartResidualCheck triggered a pause+seek landing for Abs(res) <= NUDGE_LIMIT (50)
    steps           \* 0..7 (bounds model depth)

vars == <<
    roomPhase, gate, solo, canRate, localPaused, rate, drift, landing, relanded,
    relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen,
    stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland, steps
>>

Init ==
    /\ roomPhase = "playing"
    /\ gate = "normal"
    /\ solo = FALSE
    /\ canRate = TRUE
    /\ localPaused = FALSE
    /\ rate = "normal"
    /\ drift = 0
    /\ landing = "none"
    /\ relanded = FALSE
    /\ relandCount = 0
    /\ nudgeAvg = AvgNull
    /\ nudgeOver = FALSE
    /\ nudgeResting = FALSE
    /\ nudgeNow = FALSE
    /\ promptOpen = FALSE
    /\ stayBase = 0
    /\ inSyncSent = FALSE
    /\ keyEpoch = 1
    /\ pausedMissed = FALSE
    /\ rateFlipped = FALSE
    /\ smallReland = FALSE
    /\ steps = 0

\* Pure controller nudge() helper (controller.ts:175-210)
\* Uses smoothed drift (nextAvg) for rate choice, holds one steady rate while nudging, and stops + rests when
\* Abs(d) < RATE_STOP (2) OR drift crosses zero (preventing direct fast<->slow flip).
NudgeUpdate(d, curRate, cRate, avg, over, resting, nowFlag) ==
    IF ~cRate
    THEN <<"normal", AvgNull, FALSE, FALSE, FALSE>>
    ELSE LET nextAvg == SmoothAvg(avg, d)
             des == DesiredRate(nextAvg)
             crossed == (curRate = "fast" /\ d <= 0) \/ (curRate = "slow" /\ d >= 0)
         IN IF curRate # "normal"
            THEN IF Abs(d) < 2 \/ crossed \* RATE_STOP (20ms) or zero-crossing
                 THEN <<"normal", AvgNull, FALSE, TRUE, FALSE>>
                 ELSE <<curRate, nextAvg, over, resting, nowFlag>> \* hold steady rate
            ELSE IF nowFlag
                 THEN IF Abs(d) >= 2 /\ des # "normal"
                      THEN <<des, nextAvg, over, resting, FALSE>>
                      ELSE <<curRate, nextAvg, over, resting, FALSE>>
                 ELSE IF Abs(nextAvg) <= 10 \* RATE_START (100ms)
                      THEN <<curRate, nextAvg, FALSE, resting, FALSE>>
                      ELSE IF ~over
                           THEN <<curRate, nextAvg, TRUE, resting, FALSE>>
                           ELSE IF resting
                                THEN <<curRate, nextAvg, over, resting, FALSE>>
                                ELSE <<des, nextAvg, FALSE, resting, FALSE>>

\* Controller step() (controller.ts)
ControllerStep ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ IF roomPhase # "playing"
       THEN /\ landing' = "none"
            /\ localPaused' = TRUE
            /\ rate' = "normal"
            /\ drift' = 0
            /\ nudgeAvg' = AvgNull
            /\ nudgeOver' = FALSE
            /\ nudgeResting' = FALSE
            /\ nudgeNow' = FALSE
            /\ promptOpen' = FALSE
            /\ UNCHANGED <<roomPhase, gate, solo, canRate, relanded, relandCount, stayBase,
                           inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
       ELSE IF landing # "none"
            THEN IF landing = "played"
                 THEN IF ~localPaused
                      THEN /\ landing' = "none"
                           /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, rate, drift, relanded,
                                          relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                          promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                      ELSE \* PLAY_GRACE fallback: re-seek with doubled lead
                           /\ landing' = "seeking"
                           /\ rate' = "normal"
                           /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, drift, relanded,
                                          relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                          promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                 ELSE \* landing = "seeking" -> ready to playAt
                      /\ landing' = "played"
                      /\ localPaused' = FALSE
                      /\ drift' \in {-60, -15, 0, 15, 60}
                      /\ UNCHANGED <<roomPhase, gate, solo, canRate, rate, relanded,
                                     relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                     promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
            ELSE \* Normal playing step
                 LET absD == Abs(drift)
                 IN CASE gate = "joining" ->
                         IF localPaused \/ absD > 50
                         THEN /\ landing' = "seeking"
                              /\ localPaused' = TRUE
                              /\ rate' = "normal"
                              /\ nudgeAvg' = AvgNull
                              /\ nudgeOver' = FALSE
                              /\ nudgeResting' = FALSE
                              /\ nudgeNow' = FALSE
                              /\ UNCHANGED <<roomPhase, gate, solo, canRate, drift, relanded, relandCount,
                                             promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                         ELSE LET res == NudgeUpdate(drift, rate, canRate, nudgeAvg, nudgeOver, nudgeResting, nudgeNow)
                                  flipped == (rate = "fast" /\ res[1] = "slow") \/ (rate = "slow" /\ res[1] = "fast")
                              IN /\ rate' = res[1]
                                 /\ rateFlipped' = (rateFlipped \/ flipped)
                                 /\ nudgeAvg' = res[2]
                                 /\ nudgeOver' = res[3]
                                 /\ nudgeResting' = res[4]
                                 /\ nudgeNow' = res[5]
                                 /\ inSyncSent' = TRUE
                                 /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, drift, landing,
                                                relanded, relandCount, promptOpen, stayBase, keyEpoch, pausedMissed, smallReland>>
                      [] gate = "catch_up" ->
                         IF localPaused
                         THEN IF absD <= 50
                              THEN \* Already within READY_TOL: reset rate and immediate playAt without landing seek
                                   /\ localPaused' = FALSE
                                   /\ rate' = "normal"
                                   /\ nudgeAvg' = AvgNull
                                   /\ nudgeOver' = FALSE
                                   /\ nudgeResting' = FALSE
                                   /\ nudgeNow' = FALSE
                                   /\ UNCHANGED <<roomPhase, gate, solo, canRate, drift, landing, relanded,
                                                  relandCount, promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                              ELSE /\ landing' = "seeking"
                                   /\ localPaused' = TRUE
                                   /\ rate' = "normal"
                                   /\ nudgeAvg' = AvgNull
                                   /\ nudgeOver' = FALSE
                                   /\ nudgeResting' = FALSE
                                   /\ nudgeNow' = FALSE
                                   /\ UNCHANGED <<roomPhase, gate, solo, canRate, drift, relanded, relandCount,
                                                  promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                         ELSE IF absD >= 200
                         THEN /\ landing' = "seeking"
                              /\ localPaused' = TRUE
                              /\ rate' = "normal"
                              /\ nudgeAvg' = AvgNull
                              /\ nudgeOver' = FALSE
                              /\ nudgeResting' = FALSE
                              /\ nudgeNow' = FALSE
                              /\ UNCHANGED <<roomPhase, gate, solo, canRate, drift, relanded, relandCount,
                                             promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                         ELSE LET res == NudgeUpdate(drift, rate, canRate, nudgeAvg, nudgeOver, nudgeResting, nudgeNow)
                                  flipped == (rate = "fast" /\ res[1] = "slow") \/ (rate = "slow" /\ res[1] = "fast")
                              IN /\ rate' = res[1]
                                 /\ rateFlipped' = (rateFlipped \/ flipped)
                                 /\ nudgeAvg' = res[2]
                                 /\ nudgeOver' = res[3]
                                 /\ nudgeResting' = res[4]
                                 /\ nudgeNow' = res[5]
                                 /\ pausedMissed' = (pausedMissed \/ localPaused)
                                 /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, drift, landing,
                                                relanded, relandCount, promptOpen, stayBase, inSyncSent, keyEpoch, smallReland>>
                      [] OTHER -> \* gate = "normal"
                         IF localPaused
                         THEN IF absD <= 50
                              THEN \* Already within READY_TOL: reset rate and immediate playAt without landing seek
                                   /\ localPaused' = FALSE
                                   /\ rate' = "normal"
                                   /\ nudgeAvg' = AvgNull
                                   /\ nudgeOver' = FALSE
                                   /\ nudgeResting' = FALSE
                                   /\ nudgeNow' = FALSE
                                   /\ UNCHANGED <<roomPhase, gate, solo, canRate, drift, landing, relanded,
                                                  relandCount, promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                              ELSE /\ landing' = "seeking"
                                   /\ localPaused' = TRUE
                                   /\ rate' = "normal"
                                   /\ promptOpen' = FALSE
                                   /\ nudgeAvg' = AvgNull
                                   /\ nudgeOver' = FALSE
                                   /\ nudgeResting' = FALSE
                                   /\ nudgeNow' = FALSE
                                   /\ UNCHANGED <<roomPhase, gate, solo, canRate, drift, relanded, relandCount,
                                                  stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                         ELSE IF solo
                         THEN \* Sole watching member: never rate-nudge, never re-land, never prompt; moss re-anchors via report.
                              /\ rate' = "normal"
                              /\ promptOpen' = FALSE
                              /\ stayBase' = 0
                              /\ nudgeAvg' = AvgNull
                              /\ nudgeOver' = FALSE
                              /\ nudgeResting' = FALSE
                              /\ nudgeNow' = FALSE
                              /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, drift, landing,
                                             relanded, relandCount, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                         ELSE IF promptOpen
                         THEN IF absD < 200
                              THEN /\ promptOpen' = FALSE
                                   /\ stayBase' = 0
                                   /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, rate, drift, landing,
                                                  relanded, relandCount, nudgeAvg, nudgeOver, nudgeResting,
                                                  nudgeNow, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                              ELSE \/ ( /\ promptOpen' = FALSE
                                        /\ landing' = "seeking"
                                        /\ localPaused' = TRUE
                                        /\ rate' = "normal"
                                        /\ UNCHANGED <<roomPhase, gate, solo, canRate, drift, relanded, relandCount,
                                                       nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                                       stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>)
                                   \/ ( /\ promptOpen' = FALSE
                                        /\ stayBase' = absD
                                        /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, rate, drift, landing,
                                                       relanded, relandCount, nudgeAvg, nudgeOver, nudgeResting,
                                                       nudgeNow, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>)
                         ELSE IF absD < 200
                              THEN LET res == NudgeUpdate(drift, rate, canRate, nudgeAvg, nudgeOver, nudgeResting, nudgeNow)
                                       flipped == (rate = "fast" /\ res[1] = "slow") \/ (rate = "slow" /\ res[1] = "fast")
                                   IN /\ rate' = res[1]
                                      /\ rateFlipped' = (rateFlipped \/ flipped)
                                      /\ nudgeAvg' = res[2]
                                      /\ nudgeOver' = res[3]
                                      /\ nudgeResting' = res[4]
                                      /\ nudgeNow' = res[5]
                                      /\ stayBase' = 0
                                      /\ pausedMissed' = (pausedMissed \/ localPaused)
                                      /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, drift, landing,
                                                     relanded, relandCount, promptOpen, inSyncSent, keyEpoch, smallReland>>
                              ELSE IF relanded /\ stayBase = 0
                                   THEN /\ landing' = "seeking"
                                        /\ localPaused' = TRUE
                                        /\ rate' = "normal"
                                        /\ relanded' = TRUE
                                        /\ UNCHANGED <<roomPhase, gate, solo, canRate, drift, relandCount,
                                                       nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                                       promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                                   ELSE IF stayBase # 0 /\ absD <= stayBase
                                        THEN /\ rate' = "normal"
                                             /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, drift, landing,
                                                            relanded, relandCount, nudgeAvg, nudgeOver, nudgeResting,
                                                            nudgeNow, promptOpen, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
                                        ELSE /\ rate' = "normal"
                                             /\ promptOpen' = TRUE
                                             /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, drift, landing,
                                                            relanded, relandCount, nudgeAvg, nudgeOver, nudgeResting,
                                                            nudgeNow, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* Start residual check after playAt (controller.ts:317-333)
\* Only errors > NUDGE_LIMIT (50) trigger a pause+seek re-land; smaller errors (<= 50) nudge when canRate else accept.
StartResidualCheck(res) ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ roomPhase = "playing"
    /\ landing = "none"
    /\ ~localPaused
    /\ ~(solo /\ gate = "normal")
    /\ IF ~relanded /\ Abs(res) > 50
       THEN /\ landing' = "seeking"
            /\ localPaused' = TRUE
            /\ rate' = "normal"
            /\ relanded' = TRUE
            /\ relandCount' = IF relandCount < 2 THEN relandCount + 1 ELSE 2
            /\ promptOpen' = FALSE
            /\ smallReland' = (smallReland \/ Abs(res) <= 50)
            /\ UNCHANGED <<roomPhase, gate, solo, canRate, drift, nudgeAvg, nudgeOver, nudgeResting,
                           nudgeNow, stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped>>
       ELSE IF canRate /\ Abs(res) > 10
            THEN /\ nudgeNow' = TRUE
                 /\ drift' = res
                 /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, rate, landing, relanded,
                                relandCount, nudgeAvg, nudgeOver, nudgeResting, promptOpen,
                                stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
            ELSE UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, rate, drift, landing, relanded,
                             relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen,
                             stayBase, inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* Driver.checkRateJump (driver.ts:583-601): engine clock jumped >= 150ms on playbackRate change -> disables rateOk.
RateJumpDetected ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ roomPhase = "playing"
    /\ ~localPaused
    /\ landing = "none"
    /\ canRate
    /\ rate # "normal"
    /\ canRate' = FALSE
    /\ rate' = "normal"
    /\ drift' = 60
    /\ UNCHANGED <<roomPhase, gate, solo, localPaused, landing, relanded, relandCount,
                   nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase,
                   inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* Physical playback effect of active nudge rate (moves drift toward 0)
RateProgress ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ roomPhase = "playing"
    /\ ~localPaused
    /\ rate # "normal"
    /\ drift' = StepTowardZero(drift)
    /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, rate, landing, relanded, relandCount,
                   nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase, inSyncSent,
                   keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* Solo watcher sends report -> moss re-anchors room timeline to solo watcher (drift -> 0)
SoloReportReanchor ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ roomPhase = "playing"
    /\ gate = "normal"
    /\ solo
    /\ ~localPaused
    /\ landing = "none"
    /\ drift # 0
    /\ drift' = 0
    /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, rate, landing, relanded, relandCount,
                   nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase, inSyncSent,
                   keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* External pause (e.g., missed anchor during seek, or browser paused element)
ExternalPause ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ roomPhase = "playing"
    /\ landing = "none"
    /\ ~localPaused
    /\ localPaused' = TRUE
    /\ UNCHANGED <<roomPhase, gate, solo, canRate, rate, drift, landing, relanded, relandCount,
                   nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase, inSyncSent,
                   keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* Network stall or external drift spike (including zero-crossing overshoot spike)
DriftSpike(d) ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ roomPhase = "playing"
    /\ landing = "none"
    /\ drift # d
    /\ drift' = d
    /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, rate, landing, relanded, relandCount,
                   nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase, inSyncSent,
                   keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* User toggles "Smooth catch-up" pref (RoomSettings.tsx)
ToggleNudgePref ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ canRate' = ~canRate
    /\ UNCHANGED <<roomPhase, gate, solo, localPaused, rate, drift, landing, relanded, relandCount,
                   nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase, inSyncSent,
                   keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* A second watcher joins or leaves (Driver.handle('members') updates solo and runs step synchronously)
ToggleSolo ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ solo' = ~solo
    /\ IF ~solo
       THEN /\ promptOpen' = FALSE
            /\ IF gate = "normal" /\ roomPhase = "playing" /\ ~localPaused /\ landing = "none"
               THEN /\ rate' = "normal"
                    /\ stayBase' = 0
                    /\ nudgeAvg' = AvgNull
                    /\ nudgeOver' = FALSE
                    /\ nudgeResting' = FALSE
                    /\ nudgeNow' = FALSE
                    /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, drift, landing, relanded, relandCount,
                                   inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>
               ELSE UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, drift, landing, relanded, relandCount,
                                nudgeAvg, nudgeOver, nudgeResting, nudgeNow, stayBase, inSyncSent,
                                keyEpoch, pausedMissed, rateFlipped, smallReland>>
       ELSE UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, drift, landing, relanded, relandCount,
                       nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase, inSyncSent,
                       keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* Room pauses or seeks (new keyEpoch resets relanded, prompt, nudge, landing, inSyncSent)
RoomChangeKey(newP) ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ keyEpoch < 2
    /\ keyEpoch' = keyEpoch + 1
    /\ roomPhase' = newP
    /\ landing' = "none"
    /\ relanded' = FALSE
    /\ relandCount' = 0
    /\ promptOpen' = FALSE
    /\ stayBase' = 0
    /\ inSyncSent' = FALSE
    /\ nudgeAvg' = AvgNull
    /\ nudgeOver' = FALSE
    /\ nudgeResting' = FALSE
    /\ nudgeNow' = FALSE
    /\ UNCHANGED <<gate, solo, canRate, localPaused, rate, drift, pausedMissed, rateFlipped, smallReland>>

\* Nudge rest timer expires
RestExpire ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ nudgeResting
    /\ nudgeResting' = FALSE
    /\ UNCHANGED <<roomPhase, gate, solo, canRate, localPaused, rate, drift, landing, relanded,
                   relandCount, nudgeAvg, nudgeOver, nudgeNow, promptOpen, stayBase,
                   inSyncSent, keyEpoch, pausedMissed, rateFlipped, smallReland>>

\* Gate changes between normal, joining, catch_up (Driver.handle runs step synchronously -> closes DriftPrompt, resets solo rate)
ChangeGate(g) ==
    /\ steps < 7
    /\ steps' = steps + 1
    /\ gate # g
    /\ gate' = g
    /\ inSyncSent' = IF g # "joining" THEN FALSE ELSE inSyncSent
    /\ promptOpen' = IF g # "normal" THEN FALSE ELSE promptOpen
    /\ rate' = IF g = "normal" /\ solo /\ roomPhase = "playing" /\ ~localPaused /\ landing = "none" THEN "normal" ELSE rate
    /\ UNCHANGED <<roomPhase, solo, canRate, localPaused, drift, landing, relanded,
                   relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                   stayBase, keyEpoch, pausedMissed, rateFlipped, smallReland>>

Done ==
    /\ steps = 7
    /\ UNCHANGED vars

Next ==
    \/ ControllerStep
    \/ StartResidualCheck(15) \/ StartResidualCheck(60) \/ StartResidualCheck(-60)
    \/ RateJumpDetected
    \/ RateProgress
    \/ SoloReportReanchor
    \/ ExternalPause
    \/ DriftSpike(15) \/ DriftSpike(-15) \/ DriftSpike(250) \/ DriftSpike(0)
    \/ ToggleNudgePref
    \/ ToggleSolo
    \/ RoomChangeKey("paused") \/ RoomChangeKey("playing")
    \/ RestExpire
    \/ ChangeGate("normal") \/ ChangeGate("joining") \/ ChangeGate("catch_up")
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Invariants ----

TypeOK ==
    /\ roomPhase \in {"playing", "paused", "waiting", "ended"}
    /\ gate \in {"normal", "joining", "catch_up"}
    /\ solo \in BOOLEAN
    /\ canRate \in BOOLEAN
    /\ rate \in {"slow", "normal", "fast"}
    /\ drift \in DriftValues
    /\ landing \in {"none", "seeking", "played"}
    /\ relandCount \in 0..2

\* 1. Within one key epoch, startResidualMs causes at most one re-land.
NoDoubleReland ==
    relandCount <= 1

\* 2. While landing, playback rate is never left skewed (always reset to normal on landing).
RateNormalDuringLanding ==
    (landing # "none") => (rate = "normal")

\* 3. A DriftPrompt only opens in normal gate while playing and NOT solo.
PromptOnlyInNormalPlaying ==
    promptOpen => (gate = "normal" /\ roomPhase = "playing" /\ ~solo)

\* 4. A room key change resets inSyncSent for joining clients so they can re-sync if an earlier in_sync missed Playing.
InSyncResetsOnRoomChange ==
    (gate = "joining" /\ roomPhase # "playing") => ~inSyncSent

\* 5. A solo watching member in normal gate while playing never runs a skewed playback rate or drift prompt.
SoloNeverNudgesOrPrompts ==
    (solo /\ gate = "normal" /\ roomPhase = "playing" /\ ~localPaused /\ landing = "none")
        => (rate = "normal" /\ ~promptOpen)

\* 6. Playback rate never flips directly from fast to slow (or slow to fast) across zero without stopping at normal.
NoRateFlipWithoutNormal ==
    ~rateFlipped

\* 7. A local paused player while roomPhase = "playing" is always recovered by ControllerStep (never left paused).
PausedPlayerRecoversOnStep ==
    ~pausedMissed

\* 8. Start residuals <= NUDGE_LIMIT (500ms) never trigger a disruptive pause+seek re-land (even when canRate = FALSE).
NoSmallStartReland ==
    ~smallReland

=============================================================================
