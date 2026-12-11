------------------------- MODULE UsenetPoolAdmission -------------------------
(***************************************************************************)
(* NNTP request admission (`crates/usenet/src/nntp/downloads.rs`) and      *)
(* provider connection pool + account slot sharing across `Client::replace`*)
(* (`crates/usenet/src/nntp/pool.rs`, `crates/usenet/src/nntp/client.rs`). *)
(*                                                                         *)
(* Models one provider account (MaxConn connections, pipeline depth 1 so   *)
(* TotalPermits = MaxConn) across an initial pool (pool 1) and an optional *)
(* `Client::replace` that retires pool 1 and opens pool 2 sharing the same *)
(* `Account` slot counter (`Account::reserve` / `Account::release`).       *)
(*                                                                         *)
(* Constants match `crates/usenet/src/nntp/pool.rs`:                       *)
(*   MaxConn = 4  =>  STREAM_HEADROOM_MIN_CONNECTIONS = 4 (stream = 1),    *)
(*                    health_reserve(4) = 1,                               *)
(*                    headroom(Stream) = 0, headroom(Health) = 1,          *)
(*                    headroom(Queue)  = 2,                                *)
(*                    Downloads queue_cap = MaxConn - 1 = 3.               *)
(*                                                                         *)
(* `CheckHealthReserve` and `CheckAccountReserve` are TRUE for the real    *)
(* code, and set to FALSE only in broken-variant configs to prove the      *)
(* invariants catch real regressions.                                      *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets, TLC

CONSTANTS
    QueueTasks,          \* finite set of queue tasks
    HealthTasks,         \* finite set of health tasks
    StreamTasks,         \* finite set of stream tasks
    MaxConn,             \* provider max_connections (e.g. 4)
    MaxReplaces,         \* max Client::replace calls (0 or 1)
    CheckHealthReserve,  \* TRUE in real code (`downloads.rs` & `pool.rs`)
    CheckAccountReserve  \* TRUE in real code (`pool.rs:700` Account::reserve)

Tasks == QueueTasks \cup HealthTasks \cup StreamTasks
WorkloadOf(t) ==
    IF t \in StreamTasks THEN "stream"
    ELSE IF t \in QueueTasks THEN "queue"
    ELSE "health"

Pools == 1..(MaxReplaces + 1)
Workloads == {"stream", "queue", "health"}

ExpectedHealthReserve ==
    IF MaxConn <= 1 THEN 0
    ELSE IF MaxConn < 16 THEN 1
    ELSE 2

HealthReserve == IF CheckHealthReserve THEN ExpectedHealthReserve ELSE 0

StreamHeadroom == IF MaxConn >= 4 THEN 1 ELSE 0

ExpectedQueueHeadroom == StreamHeadroom + ExpectedHealthReserve

Headroom(w) ==
    IF w = "stream" THEN 0
    ELSE IF w = "health" THEN StreamHeadroom
    ELSE StreamHeadroom + HealthReserve

TotalPermits == MaxConn
ExpectedQueueCap ==
    IF TotalPermits > ExpectedHealthReserve THEN TotalPermits - ExpectedHealthReserve ELSE 1
QueueCap ==
    IF TotalPermits > HealthReserve THEN TotalPermits - HealthReserve ELSE 1

VARIABLES
    \* Per-task state: "idle" | "wait_permit" | "has_permit" | "connecting" | "in_flight" | "done"
    taskState,
    \* Which pool (1 or 2) the task's snapshot belongs to (0 when idle/done)
    taskPool,
    \* Downloads state per pool (`Client::replace` creates a fresh Downloads per pool)
    free,           \* [Pools -> 0..TotalPermits]
    queueHeld,      \* [Pools -> 0..TotalPermits]
    waitQ,          \* [Pools -> [Workloads -> Seq(Tasks)]]
    closedWaiter,   \* SUBSET Tasks (oneshot receiver dropped while waiting)
    \* Shared Account across pools (`pool.rs:117-152`)
    accountSlots,   \* Nat: open + connecting across all pools of this account
    \* Per-pool connection counters (`pool.rs:155-167`)
    connecting,     \* [Pools -> 0..MaxConn]
    busyWorkers,    \* [Pools -> 0..MaxConn] (live workers with load > 0; depth 1 => load in {0,1})
    idleWorkers,    \* [Pools -> 0..MaxConn] (live workers with load = 0)
    retired,        \* [Pools -> BOOLEAN]
    activePool      \* 1..(MaxReplaces + 1)

vars == <<taskState, taskPool, free, queueHeld, waitQ, closedWaiter,
          accountSlots, connecting, busyWorkers, idleWorkers, retired, activePool>>

Max(a, b) == IF a >= b THEN a ELSE b
Sub(a, b) == IF a >= b THEN a - b ELSE 0

\* Helper: remove leading closed waiters from a lane queue (`downloads.rs:159-163`).
RECURSIVE PruneClosed(_)
PruneClosed(q) ==
    IF Len(q) = 0 THEN <<>>
    ELSE IF Head(q) \in closedWaiter THEN PruneClosed(Tail(q))
    ELSE q

\* `Lanes::fits` (`downloads.rs:49-52`), weight = 1.
Fits(p, w) ==
    /\ free[p] >= 1
    /\ (w # "queue" \/ queueHeld[p] + 1 <= QueueCap)

\* `Lanes::blocks` (`downloads.rs:56-62`), weight = 1.
Blocks(p, w) ==
    LET q == PruneClosed(waitQ[p][w])
    IN /\ Len(q) > 0
       /\ (w # "queue" \/ queueHeld[p] + 1 <= QueueCap)

\* `Lanes::queued` (`downloads.rs:66-71`): Stream < Queue < Health urgency order.
Queued(p, w) ==
    \/ Len(PruneClosed(waitQ[p][w])) > 0
    \/ (w = "queue" /\ Blocks(p, "stream"))
    \/ (w = "health" /\ (Blocks(p, "stream") \/ Blocks(p, "queue")))

\* Choose next lane to wake in `Downloads::release` (`downloads.rs:166-173`).
NextWakeLane(p, wq, fr, qh) ==
    LET streamQ == PruneClosed(wq["stream"])
        queueQ  == PruneClosed(wq["queue"])
        healthQ == PruneClosed(wq["health"])
        streamBlocks == Len(streamQ) > 0
        queueBlocks  == Len(queueQ) > 0 /\ qh + 1 <= QueueCap
        healthBlocks == Len(healthQ) > 0
    IN IF streamBlocks /\ fr >= 1 THEN "stream"
       ELSE IF ~streamBlocks /\ queueBlocks /\ fr >= 1 /\ qh + 1 <= QueueCap THEN "queue"
       ELSE IF ~streamBlocks /\ ~queueBlocks /\ healthBlocks /\ fr >= 1 THEN "health"
       ELSE "none"

\* Helper: check whether task t currently holds a Downloads permit on pool p.
HoldsPermit(t, p) ==
    taskPool[t] = p /\ taskState[t] \in {"has_permit", "connecting", "in_flight"}

\* Release one permit from `w` on pool `p`, handing it to the highest-priority
\* non-closed waiter if any (`downloads.rs:151-188`).
ReleasePermit(p, w, curTaskState) ==
    LET fr1 == free[p] + 1
        qh1 == IF w = "queue" THEN queueHeld[p] - 1 ELSE queueHeld[p]
        pruned == [l \in Workloads |-> PruneClosed(waitQ[p][l])]
        wake == NextWakeLane(p, pruned, fr1, qh1)
    IN IF wake = "none" THEN
           /\ free' = [free EXCEPT ![p] = fr1]
           /\ queueHeld' = [queueHeld EXCEPT ![p] = qh1]
           /\ waitQ' = [waitQ EXCEPT ![p] = pruned]
           /\ taskState' = curTaskState
       ELSE
           LET winner == Head(pruned[wake])
           IN /\ free' = [free EXCEPT ![p] = fr1 - 1]
              /\ queueHeld' = [queueHeld EXCEPT ![p] = IF wake = "queue" THEN qh1 + 1 ELSE qh1]
              /\ waitQ' = [waitQ EXCEPT ![p] = [pruned EXCEPT ![wake] = Tail(pruned[wake])]]
              /\ taskState' = [curTaskState EXCEPT ![winner] = "has_permit"]

TypeOK ==
    /\ taskState \in [Tasks -> {"idle", "wait_permit", "has_permit", "connecting", "in_flight", "done"}]
    /\ taskPool \in [Tasks -> 0..(MaxReplaces + 1)]
    /\ free \in [Pools -> 0..TotalPermits]
    /\ queueHeld \in [Pools -> 0..TotalPermits]
    /\ closedWaiter \subseteq Tasks
    /\ accountSlots \in Nat
    /\ connecting \in [Pools -> 0..(MaxConn + Cardinality(Tasks))]
    /\ busyWorkers \in [Pools -> 0..(MaxConn + Cardinality(Tasks))]
    /\ idleWorkers \in [Pools -> 0..(MaxConn + Cardinality(Tasks))]
    /\ retired \in [Pools -> BOOLEAN]
    /\ activePool \in Pools

Init ==
    /\ taskState = [t \in Tasks |-> "idle"]
    /\ taskPool = [t \in Tasks |-> 0]
    /\ free = [p \in Pools |-> TotalPermits]
    /\ queueHeld = [p \in Pools |-> 0]
    /\ waitQ = [p \in Pools |-> [w \in Workloads |-> <<>>]]
    /\ closedWaiter = {}
    /\ accountSlots = 0
    /\ connecting = [p \in Pools |-> 0]
    /\ busyWorkers = [p \in Pools |-> 0]
    /\ idleWorkers = [p \in Pools |-> 0]
    /\ retired = [p \in Pools |-> FALSE]
    /\ activePool = 1

\* 1. Task enters `Pool::fetch` -> `Downloads::acquire` on `activePool` (`downloads.rs:128-149`).
AcquirePermit(t) ==
    /\ taskState[t] = "idle"
    /\ LET p == activePool
           w == WorkloadOf(t)
       IN /\ taskPool' = [taskPool EXCEPT ![t] = p]
          /\ IF ~Queued(p, w) /\ Fits(p, w) THEN
                 /\ free' = [free EXCEPT ![p] = @ - 1]
                 /\ queueHeld' = [queueHeld EXCEPT ![p] = IF w = "queue" THEN @ + 1 ELSE @]
                 /\ taskState' = [taskState EXCEPT ![t] = "has_permit"]
                 /\ UNCHANGED waitQ
             ELSE
                 /\ waitQ' = [waitQ EXCEPT ![p][w] = Append(@, t)]
                 /\ taskState' = [taskState EXCEPT ![t] = "wait_permit"]
                 /\ UNCHANGED <<free, queueHeld>>
          /\ UNCHANGED <<closedWaiter, accountSlots, connecting, busyWorkers, idleWorkers, retired, activePool>>

\* 2. Waiting task is cancelled (drops oneshot receiver, `downloads.rs:148`).
CancelWaiting(t) ==
    /\ taskState[t] = "wait_permit"
    /\ taskState' = [taskState EXCEPT ![t] = "done"]
    /\ closedWaiter' = closedWaiter \cup {t}
    /\ UNCHANGED <<taskPool, free, queueHeld, waitQ, accountSlots, connecting, busyWorkers, idleWorkers, retired, activePool>>

\* 3. Task with permit runs `Pool::worker` (`pool.rs:654-712`): pick idle worker or reserve slot.
PickIdleOrReserve(t) ==
    /\ taskState[t] = "has_permit"
    /\ LET p == taskPool[t]
           w == WorkloadOf(t)
           open == busyWorkers[p] + idleWorkers[p] + connecting[p]
           used == IF CheckAccountReserve THEN Max(open, accountSlots) ELSE open
           hr == Headroom(w)
           holdHeadroom == hr > 0 /\ (idleWorkers[p] + Sub(MaxConn, used) <= hr)
           spare == used < MaxConn /\ ~holdHeadroom
       IN \/ /\ idleWorkers[p] > 0
             /\ ~holdHeadroom
             /\ idleWorkers' = [idleWorkers EXCEPT ![p] = @ - 1]
             /\ busyWorkers' = [busyWorkers EXCEPT ![p] = @ + 1]
             /\ taskState' = [taskState EXCEPT ![t] = "in_flight"]
             /\ UNCHANGED <<taskPool, free, queueHeld, waitQ, closedWaiter, accountSlots, connecting, retired, activePool>>
          \/ /\ ~(idleWorkers[p] > 0 /\ ~holdHeadroom)
             /\ spare
             /\ (~CheckAccountReserve \/ accountSlots < MaxConn)
             /\ accountSlots' = accountSlots + 1
             /\ connecting' = [connecting EXCEPT ![p] = @ + 1]
             /\ taskState' = [taskState EXCEPT ![t] = "connecting"]
             /\ UNCHANGED <<taskPool, free, queueHeld, waitQ, closedWaiter, busyWorkers, idleWorkers, retired, activePool>>

\* 4. Connection succeeds (`pool.rs:868-906`): slot moves from Connecting to Live; worker starts busy.
ConnectSucceed(t) ==
    /\ taskState[t] = "connecting"
    /\ LET p == taskPool[t]
       IN /\ connecting' = [connecting EXCEPT ![p] = @ - 1]
          /\ busyWorkers' = [busyWorkers EXCEPT ![p] = @ + 1]
          /\ taskState' = [taskState EXCEPT ![t] = "in_flight"]
          /\ UNCHANGED <<taskPool, free, queueHeld, waitQ, closedWaiter, accountSlots, idleWorkers, retired, activePool>>

\* 5. Connection fails or is cancelled (`Connecting::drop`, `pool.rs:961-969`, + `Permit::drop`).
ConnectFailOrCancel(t) ==
    /\ taskState[t] = "connecting"
    /\ LET p == taskPool[t]
           w == WorkloadOf(t)
       IN /\ connecting' = [connecting EXCEPT ![p] = @ - 1]
          /\ accountSlots' = accountSlots - 1
          /\ ReleasePermit(p, w, [taskState EXCEPT ![t] = "done"])
          /\ UNCHANGED <<taskPool, closedWaiter, busyWorkers, idleWorkers, retired, activePool>>

\* 6. Request completes (`Ticket::drop`, `pool.rs:346-350`): worker becomes idle (or closes if retired)
\*    and Downloads permit is released to next eligible waiter.
FinishRequest(t) ==
    /\ taskState[t] = "in_flight"
    /\ LET p == taskPool[t]
           w == WorkloadOf(t)
       IN /\ busyWorkers' = [busyWorkers EXCEPT ![p] = @ - 1]
          /\ IF retired[p] THEN
                 \* Retired pool's worker exits immediately when load reaches 0 (`pool.rs:1045-1050`).
                 /\ accountSlots' = accountSlots - 1
                 /\ UNCHANGED idleWorkers
             ELSE
                 /\ idleWorkers' = [idleWorkers EXCEPT ![p] = @ + 1]
                 /\ UNCHANGED accountSlots
          /\ ReleasePermit(p, w, [taskState EXCEPT ![t] = "done"])
          /\ UNCHANGED <<taskPool, closedWaiter, connecting, retired, activePool>>

\* 7. Idle connection closes on idle timeout (`Live::drop`, `pool.rs:1015-1024`).
CloseIdle(p) ==
    /\ idleWorkers[p] > 0
    /\ idleWorkers' = [idleWorkers EXCEPT ![p] = @ - 1]
    /\ accountSlots' = accountSlots - 1
    /\ UNCHANGED <<taskState, taskPool, free, queueHeld, waitQ, closedWaiter, connecting, busyWorkers, retired, activePool>>

\* 8. `Client::replace` (`client.rs:151-205`): retires activePool (closing its idle connections now),
\*    activates next pool sharing the same `Account`.
ReplacePool ==
    /\ activePool < MaxReplaces + 1
    /\ LET old == activePool
       IN /\ retired' = [retired EXCEPT ![old] = TRUE]
          /\ accountSlots' = accountSlots - idleWorkers[old]
          /\ idleWorkers' = [idleWorkers EXCEPT ![old] = 0]
          /\ activePool' = old + 1
          /\ UNCHANGED <<taskState, taskPool, free, queueHeld, waitQ, closedWaiter, connecting, busyWorkers>>

\* Valid terminal stutter so CHECK_DEADLOCK can stay enabled without false positives.
Done ==
    /\ \A t \in Tasks : taskState[t] = "done"
    /\ \A p \in Pools : idleWorkers[p] = 0 /\ busyWorkers[p] = 0 /\ connecting[p] = 0
    /\ UNCHANGED vars

Next ==
    \/ \E t \in Tasks :
           AcquirePermit(t) \/ CancelWaiting(t) \/ PickIdleOrReserve(t)
           \/ ConnectSucceed(t) \/ ConnectFailOrCancel(t) \/ FinishRequest(t)
    \/ \E p \in Pools : CloseIdle(p)
    \/ ReplacePool
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Invariants ----

RECURSIVE SumPools(_, _)
SumPools(f, S) ==
    IF S = {} THEN 0
    ELSE LET p == CHOOSE x \in S : TRUE
         IN f[p] + SumPools(f, S \ {p})

\* Downloads permit count is conserved on every pool.
PermitConservation ==
    \A p \in Pools :
        /\ free[p] + Cardinality({t \in Tasks : HoldsPermit(t, p)}) = TotalPermits
        /\ queueHeld[p] = Cardinality({t \in Tasks : HoldsPermit(t, p) /\ WorkloadOf(t) = "queue"})

\* Download queue never exceeds its promised cap (total - ExpectedHealthReserve).
QueueWithinCap ==
    \A p \in Pools : queueHeld[p] <= ExpectedQueueCap

\* Account slots always equal live + connecting connections across all pools (old + new).
AccountConservation ==
    accountSlots =
        SumPools(busyWorkers, Pools) + SumPools(idleWorkers, Pools) + SumPools(connecting, Pools)

\* Configured max_connections is NEVER exceeded, even across Client::replace!
AccountCapNeverExceeded ==
    accountSlots <= MaxConn

\* When all tasks have finished, no permits are leaked on any pool.
NoPermitLeakAtRest ==
    (\A t \in Tasks : taskState[t] \in {"idle", "done"})
        => \A p \in Pools : free[p] = TotalPermits /\ queueHeld[p] = 0

\* When all tasks and idle workers are gone, zero account slots remain held.
NoAccountLeakAtRest ==
    (/\ \A t \in Tasks : taskState[t] \in {"idle", "done"}
     /\ \A p \in Pools : idleWorkers[p] = 0)
        => accountSlots = 0

\* Health reserve guarantee (FU1c): when the download queue holds >= ExpectedQueueCap on
\* activePool and no stream/health task holds or waits for permits, Health is NOT blocked
\* and can acquire immediately.
HealthNotStarvedByQueue ==
    LET p == activePool
        noStream == \A t \in Tasks :
            WorkloadOf(t) = "stream" => (taskPool[t] # p \/ taskState[t] \in {"idle", "done"})
        noHealthHeld == \A t \in Tasks :
            WorkloadOf(t) = "health" => (taskPool[t] # p \/ taskState[t] \in {"idle", "done"})
    IN (noStream /\ noHealthHeld /\ queueHeld[p] >= ExpectedQueueCap)
           => (~Queued(p, "health") /\ Fits(p, "health"))

\* Queue headroom guarantee: when only queue tasks hold or open connections on activePool
\* (no stream/health activity on any pool), queue leaves StreamHeadroom + ExpectedHealthReserve
\* slots free.
QueueRespectsHeadroom ==
    LET onlyQueue == \A t \in Tasks :
            WorkloadOf(t) # "queue" => taskState[t] \in {"idle", "done"}
    IN (onlyQueue /\ \A p \in Pools : idleWorkers[p] = 0)
           => accountSlots <= MaxConn - ExpectedQueueHeadroom

QueueSym == Permutations(QueueTasks)

=============================================================================
