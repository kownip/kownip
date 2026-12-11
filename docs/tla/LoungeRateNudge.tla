-------------------------- MODULE LoungeRateNudge --------------------------
(***************************************************************************)
(* Client playback-rate nudging, landing, re-landing, and drift prompt     *)
(* state machine for kownip Lounge Rooms.                                  *)
(*                                                                         *)
(* Models kow/apps/app/src/lounge/controller.ts (lines 123-375) and        *)
(* kow/apps/app/src/lounge/driver.ts (lines 183-294, 504-528).             *)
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
    steps           \* 0..8 (bounds model depth)

vars == <<
    roomPhase, gate, canRate, localPaused, rate, drift, landing, relanded,
    relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen,
    stayBase, inSyncSent, keyEpoch, steps
>>

Init ==
    /\ roomPhase = "playing"
    /\ gate = "normal"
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
    /\ steps = 0

\* Pure controller nudge() helper (controller.ts:166-194)
\* Returns [rate', nudgeAvg', nudgeOver', nudgeResting', nudgeNow']
NudgeUpdate(d, curRate, cRate, avg, over, resting, nowFlag) ==
    IF ~cRate
    THEN <<"normal", AvgNull, FALSE, FALSE, FALSE>>
    ELSE LET nextAvg == SmoothAvg(avg, d)
             des == DesiredRate(d)
         IN IF curRate # "normal"
            THEN IF Abs(d) < 2 \* RATE_STOP (20ms)
                 THEN <<"normal", AvgNull, FALSE, TRUE, FALSE>>
                 ELSE <<des, nextAvg, over, resting, nowFlag>>
            ELSE IF nowFlag
                 THEN IF Abs(d) >= 2
                      THEN <<des, nextAvg, over, resting, FALSE>>
                      ELSE <<curRate, nextAvg, over, resting, FALSE>>
                 ELSE IF Abs(nextAvg) <= 10 \* RATE_START (100ms)
                      THEN <<curRate, nextAvg, FALSE, resting, FALSE>>
                      ELSE IF ~over
                           THEN <<curRate, nextAvg, TRUE, resting, FALSE>>
                           ELSE IF resting
                                THEN <<curRate, nextAvg, over, resting, FALSE>>
                                ELSE <<des, nextAvg, FALSE, resting, FALSE>>

\* Controller step() (controller.ts:134-375)
ControllerStep ==
    /\ steps < 8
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
            /\ UNCHANGED <<roomPhase, gate, canRate, relanded, relandCount, stayBase, inSyncSent, keyEpoch>>
       ELSE IF landing # "none"
            THEN IF landing = "played"
                 THEN IF ~localPaused
                      THEN /\ landing' = "none"
                           /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, drift, relanded,
                                          relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                          promptOpen, stayBase, inSyncSent, keyEpoch>>
                      ELSE \* PLAY_GRACE fallback: re-seek with doubled lead
                           /\ landing' = "seeking"
                           /\ rate' = "normal"
                           /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, drift, relanded,
                                          relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                          promptOpen, stayBase, inSyncSent, keyEpoch>>
                 ELSE \* landing = "seeking" -> ready to playAt
                      /\ landing' = "played"
                      /\ localPaused' = FALSE
                      /\ drift' \in {-60, -15, 0, 15, 60}
                      /\ UNCHANGED <<roomPhase, gate, canRate, rate, relanded,
                                     relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                     promptOpen, stayBase, inSyncSent, keyEpoch>>
            ELSE \* Normal playing step (lines 303-374)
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
                              /\ UNCHANGED <<roomPhase, gate, canRate, drift, relanded, relandCount,
                                             promptOpen, stayBase, inSyncSent, keyEpoch>>
                         ELSE LET res == NudgeUpdate(drift, rate, canRate, nudgeAvg, nudgeOver, nudgeResting, nudgeNow)
                              IN /\ rate' = res[1]
                                 /\ nudgeAvg' = res[2]
                                 /\ nudgeOver' = res[3]
                                 /\ nudgeResting' = res[4]
                                 /\ nudgeNow' = res[5]
                                 /\ inSyncSent' = TRUE
                                 /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, drift, landing,
                                                relanded, relandCount, promptOpen, stayBase, keyEpoch>>
                      [] gate = "catch_up" ->
                         IF absD >= 200
                         THEN /\ landing' = "seeking"
                              /\ localPaused' = TRUE
                              /\ rate' = "normal"
                              /\ nudgeAvg' = AvgNull
                              /\ nudgeOver' = FALSE
                              /\ nudgeResting' = FALSE
                              /\ nudgeNow' = FALSE
                              /\ UNCHANGED <<roomPhase, gate, canRate, drift, relanded, relandCount,
                                             promptOpen, stayBase, inSyncSent, keyEpoch>>
                         ELSE LET res == NudgeUpdate(drift, rate, canRate, nudgeAvg, nudgeOver, nudgeResting, nudgeNow)
                              IN /\ rate' = res[1]
                                 /\ nudgeAvg' = res[2]
                                 /\ nudgeOver' = res[3]
                                 /\ nudgeResting' = res[4]
                                 /\ nudgeNow' = res[5]
                                 /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, drift, landing,
                                                relanded, relandCount, promptOpen, stayBase, inSyncSent, keyEpoch>>
                      [] OTHER -> \* gate = "normal"
                         IF promptOpen
                         THEN IF absD < 200
                              THEN /\ promptOpen' = FALSE
                                   /\ stayBase' = 0
                                   /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, drift, landing,
                                                  relanded, relandCount, nudgeAvg, nudgeOver, nudgeResting,
                                                  nudgeNow, inSyncSent, keyEpoch>>
                              ELSE \* Either user answers "sync"/timeout -> landing, or "stay" -> stayBase
                                   \/ ( /\ promptOpen' = FALSE
                                        /\ landing' = "seeking"
                                        /\ localPaused' = TRUE
                                        /\ rate' = "normal"
                                        /\ UNCHANGED <<roomPhase, gate, canRate, drift, relanded, relandCount,
                                                       nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                                       stayBase, inSyncSent, keyEpoch>>)
                                   \/ ( /\ promptOpen' = FALSE
                                        /\ stayBase' = absD
                                        /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, drift, landing,
                                                       relanded, relandCount, nudgeAvg, nudgeOver, nudgeResting,
                                                       nudgeNow, inSyncSent, keyEpoch>>)
                         ELSE IF absD < 200
                              THEN LET res == NudgeUpdate(drift, rate, canRate, nudgeAvg, nudgeOver, nudgeResting, nudgeNow)
                                   IN /\ rate' = res[1]
                                      /\ nudgeAvg' = res[2]
                                      /\ nudgeOver' = res[3]
                                      /\ nudgeResting' = res[4]
                                      /\ nudgeNow' = res[5]
                                      /\ stayBase' = 0
                                      /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, drift, landing,
                                                     relanded, relandCount, promptOpen, inSyncSent, keyEpoch>>
                              ELSE IF relanded /\ stayBase = 0
                                   THEN /\ landing' = "seeking"
                                        /\ localPaused' = TRUE
                                        /\ rate' = "normal"
                                        /\ relanded' = TRUE
                                        /\ UNCHANGED <<roomPhase, gate, canRate, drift, relandCount,
                                                       nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                                                       promptOpen, stayBase, inSyncSent, keyEpoch>>
                                   ELSE IF stayBase # 0 /\ absD <= stayBase
                                        THEN /\ rate' = "normal"
                                             /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, drift, landing,
                                                            relanded, relandCount, nudgeAvg, nudgeOver, nudgeResting,
                                                            nudgeNow, promptOpen, stayBase, inSyncSent, keyEpoch>>
                                        ELSE /\ rate' = "normal"
                                             /\ promptOpen' = TRUE
                                             /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, drift, landing,
                                                            relanded, relandCount, nudgeAvg, nudgeOver, nudgeResting,
                                                            nudgeNow, stayBase, inSyncSent, keyEpoch>>

\* Start residual check after playAt (controller.ts:290-301)
StartResidualCheck(res) ==
    /\ steps < 8
    /\ steps' = steps + 1
    /\ roomPhase = "playing"
    /\ landing = "none"
    /\ ~localPaused
    /\ IF ~relanded /\ Abs(res) > 10 /\ ~(canRate /\ Abs(res) <= 50)
       THEN /\ landing' = "seeking"
            /\ localPaused' = TRUE
            /\ rate' = "normal"
            /\ relanded' = TRUE
            /\ relandCount' = IF relandCount < 2 THEN relandCount + 1 ELSE 2
            /\ UNCHANGED <<roomPhase, gate, canRate, drift, nudgeAvg, nudgeOver, nudgeResting,
                           nudgeNow, promptOpen, stayBase, inSyncSent, keyEpoch>>
       ELSE IF Abs(res) > 10
            THEN /\ nudgeNow' = TRUE
                 /\ drift' = res
                 /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, landing, relanded,
                                relandCount, nudgeAvg, nudgeOver, nudgeResting, promptOpen,
                                stayBase, inSyncSent, keyEpoch>>
            ELSE UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, drift, landing, relanded,
                             relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen,
                             stayBase, inSyncSent, keyEpoch>>

\* Physical playback effect of active nudge rate (moves drift toward 0)
RateProgress ==
    /\ steps < 8
    /\ steps' = steps + 1
    /\ roomPhase = "playing"
    /\ ~localPaused
    /\ rate # "normal"
    /\ drift' = StepTowardZero(drift)
    /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, landing, relanded, relandCount,
                   nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase, inSyncSent, keyEpoch>>

\* Network stall or external drift spike
DriftSpike(d) ==
    /\ steps < 8
    /\ steps' = steps + 1
    /\ roomPhase = "playing"
    /\ landing = "none"
    /\ drift # d
    /\ drift' = d
    /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, landing, relanded, relandCount,
                   nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase, inSyncSent, keyEpoch>>

\* User toggles "Speed up or slow down to catch up" pref (RoomSettings.tsx:95)
ToggleNudgePref ==
    /\ steps < 8
    /\ steps' = steps + 1
    /\ canRate' = ~canRate
    /\ UNCHANGED <<roomPhase, gate, localPaused, rate, drift, landing, relanded, relandCount,
                   nudgeAvg, nudgeOver, nudgeResting, nudgeNow, promptOpen, stayBase, inSyncSent, keyEpoch>>

\* Room pauses or seeks (new keyEpoch resets relanded, prompt, nudge, landing, inSyncSent)
RoomChangeKey(newP) ==
    /\ steps < 8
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
    /\ UNCHANGED <<gate, canRate, localPaused, rate, drift>>

\* Nudge rest timer expires
RestExpire ==
    /\ steps < 8
    /\ steps' = steps + 1
    /\ nudgeResting
    /\ nudgeResting' = FALSE
    /\ UNCHANGED <<roomPhase, gate, canRate, localPaused, rate, drift, landing, relanded,
                   relandCount, nudgeAvg, nudgeOver, nudgeNow, promptOpen, stayBase,
                   inSyncSent, keyEpoch>>

\* Gate changes between normal, joining, catch_up (Driver.handle runs step synchronously -> closes DriftPrompt)
ChangeGate(g) ==
    /\ steps < 8
    /\ steps' = steps + 1
    /\ gate # g
    /\ gate' = g
    /\ inSyncSent' = IF g # "joining" THEN FALSE ELSE inSyncSent
    /\ promptOpen' = IF g # "normal" THEN FALSE ELSE promptOpen
    /\ UNCHANGED <<roomPhase, canRate, localPaused, rate, drift, landing, relanded,
                   relandCount, nudgeAvg, nudgeOver, nudgeResting, nudgeNow,
                   stayBase, keyEpoch>>

Done ==
    /\ steps = 8
    /\ UNCHANGED vars

Next ==
    \/ ControllerStep
    \/ StartResidualCheck(15) \/ StartResidualCheck(60) \/ StartResidualCheck(-60)
    \/ RateProgress
    \/ DriftSpike(15) \/ DriftSpike(-15) \/ DriftSpike(250) \/ DriftSpike(0)
    \/ ToggleNudgePref
    \/ RoomChangeKey("paused") \/ RoomChangeKey("playing")
    \/ RestExpire
    \/ ChangeGate("normal") \/ ChangeGate("joining") \/ ChangeGate("catch_up")
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Invariants ----

TypeOK ==
    /\ roomPhase \in {"playing", "paused", "waiting", "ended"}
    /\ gate \in {"normal", "joining", "catch_up"}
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

\* 3. A DriftPrompt only opens in normal gate while playing.
PromptOnlyInNormalPlaying ==
    promptOpen => (gate = "normal" /\ roomPhase = "playing")

\* 4. A room key change resets inSyncSent for joining clients so they can re-sync if an earlier in_sync missed Playing.
InSyncResetsOnRoomChange ==
    (gate = "joining" /\ roomPhase # "playing") => ~inSyncSent

=============================================================================
