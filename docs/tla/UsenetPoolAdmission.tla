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
(* Stream tasks start either needed (a read waits for them) or as read-    *)
(* ahead (`Need`), which a read may come to need at any time (`Raise`).    *)
(* Read-ahead holds at most `AheadCap` slots of a pool (`Lanes::ahead`);   *)
(* the pool changes that limit with what it measures (`SetAhead`).         *)
(*                                                                         *)
(* `CheckHealthReserve`, `CheckAccountReserve`, `NeededFirst`,             *)
(* `RaiseHandsOut` and `LeaverHandsOut` are TRUE for the real code, and    *)
(* set to FALSE only in broken variants to prove the properties catch      *)
(* real regressions.                                                       *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets, TLC

CONSTANTS
    QueueTasks,          \* finite set of queue tasks
    HealthTasks,         \* finite set of health tasks
    StreamTasks,         \* finite set of stream tasks
    AheadTasks,          \* the stream tasks that start as read-ahead
    AheadCap,            \* slots read-ahead may hold in a pool at first
    MaxCapChanges,       \* changes of that limit
    MaxConn,             \* provider max_connections (e.g. 4)
    MaxReplaces,         \* max Client::replace calls (0 or 1)
    CheckHealthReserve,  \* TRUE in real code (`downloads.rs` & `pool.rs`)
    CheckAccountReserve, \* TRUE in real code (`pool.rs` Account::reserve)
    NeededFirst,         \* TRUE in real code; FALSE: a lane is first in, first out
    RaiseHandsOut,       \* TRUE in real code; FALSE: a raised need wakes nobody
    LeaverHandsOut       \* TRUE in real code; FALSE: a waiter leaves without a hand-out

ASSUME AheadTasks \subseteq StreamTasks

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
    aheadHeld,      \* [Pools -> 0..TotalPermits] slots granted as read-ahead
    aheadCap,       \* [Pools -> 1..TotalPermits]
    asAhead,        \* SUBSET Tasks: granted as read-ahead (`Held::ahead`)
    needed,         \* SUBSET Tasks: a read waits for it (`Need::is_now`)
    capChanges,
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

ahead == <<aheadHeld, aheadCap, asAhead, needed, capChanges>>
vars == <<taskState, taskPool, free, queueHeld, ahead, waitQ, closedWaiter,
          accountSlots, connecting, busyWorkers, idleWorkers, retired, activePool>>

Max(a, b) == IF a >= b THEN a ELSE b
Sub(a, b) == IF a >= b THEN a - b ELSE 0

\* A lock hold works on a record `l` of one pool's lanes: `free`, `held` (by the queue),
\* `ahead` (by read-ahead) and `cap` (its limit), `q` (the waiters), `need` (what a read
\* waits for), `as` (granted as read-ahead) and `ts` (taskState).
Lanes(p, ts) ==
    [free |-> free[p], held |-> queueHeld[p], ahead |-> aheadHeld[p], cap |-> aheadCap[p],
     q |-> waitQ[p], need |-> needed, as |-> asAhead, ts |-> ts]

\* `Ask::ahead`.
IsAhead(t, need) == t \in StreamTasks /\ t \notin need

\* `hand_out` drops the waiters that left first (`retain`).
Live(q) == SelectSeq(q, LAMBDA t : t \notin closedWaiter)

\* `Lanes::ahead_fits`, weight = 1.
AheadFits(l, t) == ~IsAhead(t, l.need) \/ l.ahead = 0 \/ l.ahead + 1 <= l.cap

\* `Lanes::next`: the place in lane `q` of the waiter to serve, 0 for none.
FirstIn(at) == IF at = {} THEN 0 ELSE CHOOSE i \in at : \A j \in at : i <= j
NextIn(l, q) ==
    LET read == {i \in DOMAIN q : ~IsAhead(q[i], l.need)}
    IN IF NeededFirst /\ read # {} THEN FirstIn(read)
       ELSE FirstIn({i \in DOMAIN q : AheadFits(l, q[i])})

\* The lane `hand_out` serves: the most urgent one with waiters that `Lanes::blocks`.
NextLane(l) ==
    IF Len(l.q["stream"]) > 0 THEN "stream"
    ELSE IF Len(l.q["queue"]) > 0 /\ l.held + 1 <= QueueCap THEN "queue"
    ELSE IF Len(l.q["health"]) > 0 THEN "health"
    ELSE "none"

\* `Downloads::hand_out`: gives free slots out until the next waiter does not fit.
RECURSIVE Serve(_)
Serve(l) ==
    LET lane == NextLane(l)
        at == IF lane = "none" THEN 0 ELSE NextIn(l, l.q[lane])
    IN IF at = 0 \/ l.free = 0 THEN l
       ELSE LET t == l.q[lane][at]
                counts == IsAhead(t, l.need)
            IN Serve([l EXCEPT
                !.free = @ - 1,
                !.held = IF lane = "queue" THEN @ + 1 ELSE @,
                !.ahead = IF counts THEN @ + 1 ELSE @,
                !.as = IF counts THEN @ \cup {t} ELSE @,
                !.q[lane] = SubSeq(@, 1, at - 1) \o SubSeq(@, at + 1, Len(@)),
                !.ts[t] = "has_permit"])
HandOut(l) == Serve([l EXCEPT !.q = [w \in Workloads |-> Live(@[w])]])

\* The lanes of pool `p` become `l`.
SetLanes(p, l) ==
    /\ free' = [free EXCEPT ![p] = l.free]
    /\ queueHeld' = [queueHeld EXCEPT ![p] = l.held]
    /\ aheadHeld' = [aheadHeld EXCEPT ![p] = l.ahead]
    /\ asAhead' = l.as
    /\ waitQ' = [waitQ EXCEPT ![p] = l.q]
    /\ taskState' = l.ts

\* Helper: check whether task t currently holds a Downloads permit on pool p.
HoldsPermit(t, p) ==
    taskPool[t] = p /\ taskState[t] \in {"has_permit", "connecting", "in_flight"}

\* `Permit::drop` of task `t` on pool `p`: its slot back (`Lanes::give`), then `hand_out`.
ReleasePermit(p, t, curTaskState) ==
    LET l == Lanes(p, curTaskState)
        was == IF t \in asAhead THEN 1 ELSE 0
    IN SetLanes(p, HandOut(
        [l EXCEPT !.free = @ + 1,
                  !.held = IF WorkloadOf(t) = "queue" THEN @ - 1 ELSE @,
                  !.ahead = @ - was,
                  !.as = @ \ {t}]))

TypeOK ==
    /\ taskState \in [Tasks -> {"idle", "wait_permit", "has_permit", "connecting", "in_flight", "done"}]
    /\ taskPool \in [Tasks -> 0..(MaxReplaces + 1)]
    /\ free \in [Pools -> 0..TotalPermits]
    /\ queueHeld \in [Pools -> 0..TotalPermits]
    /\ aheadHeld \in [Pools -> 0..TotalPermits]
    /\ aheadCap \in [Pools -> 1..TotalPermits]
    /\ asAhead \subseteq AheadTasks
    /\ needed \subseteq Tasks
    /\ capChanges \in 0..MaxCapChanges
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
    /\ aheadHeld = [p \in Pools |-> 0]
    /\ aheadCap = [p \in Pools |-> AheadCap]
    /\ asAhead = {}
    /\ needed = Tasks \ AheadTasks
    /\ capChanges = 0
    /\ waitQ = [p \in Pools |-> [w \in Workloads |-> <<>>]]
    /\ closedWaiter = {}
    /\ accountSlots = 0
    /\ connecting = [p \in Pools |-> 0]
    /\ busyWorkers = [p \in Pools |-> 0]
    /\ idleWorkers = [p \in Pools |-> 0]
    /\ retired = [p \in Pools |-> FALSE]
    /\ activePool = 1

\* 1. Task enters `Pool::fetch` -> `Downloads::acquire` on `activePool`: it joins its lane,
\*    then `hand_out` (two holds of the lock; one between them only serves it earlier).
AcquirePermit(t) ==
    /\ taskState[t] = "idle"
    /\ LET p == activePool
           l == Lanes(p, [taskState EXCEPT ![t] = "wait_permit"])
       IN /\ taskPool' = [taskPool EXCEPT ![t] = p]
          /\ SetLanes(p, HandOut([l EXCEPT !.q[WorkloadOf(t)] = Append(@, t)]))
          /\ UNCHANGED <<aheadCap, needed, capChanges, closedWaiter, accountSlots, connecting, busyWorkers, idleWorkers, retired, activePool>>

\* 2. Waiting task is cancelled: it drops its oneshot receiver, then `HandOn` hands out the
\*    slots it kept from others.
CancelWaiting(t) ==
    /\ taskState[t] = "wait_permit"
    /\ LET p == taskPool[t]
           w == WorkloadOf(t)
           l == [Lanes(p, [taskState EXCEPT ![t] = "done"]) EXCEPT
                   !.q[w] = SelectSeq(@, LAMBDA x : x # t)]
       IN IF LeaverHandsOut
          THEN SetLanes(p, HandOut(l)) /\ UNCHANGED closedWaiter
          ELSE /\ closedWaiter' = closedWaiter \cup {t}
               /\ taskState' = [taskState EXCEPT ![t] = "done"]
               /\ UNCHANGED <<free, queueHeld, aheadHeld, asAhead, waitQ>>
    /\ UNCHANGED <<taskPool, aheadCap, needed, capChanges, accountSlots, connecting, busyWorkers, idleWorkers, retired, activePool>>

\* A read comes to wait for a read-ahead (`Need::raise`): its `acquire` wakes and hands
\* out. The flag and the hand-out are one step.
Raise(t) ==
    /\ IsAhead(t, needed)
    /\ taskState[t] \in {"idle", "wait_permit", "has_permit", "connecting", "in_flight"}
    /\ needed' = needed \cup {t}
    /\ IF taskState[t] = "wait_permit" /\ RaiseHandsOut
       THEN SetLanes(taskPool[t], HandOut([Lanes(taskPool[t], taskState) EXCEPT
                                          !.need = @ \cup {t}]))
       ELSE UNCHANGED <<taskState, free, queueHeld, aheadHeld, asAhead, waitQ>>
    /\ UNCHANGED <<taskPool, aheadCap, capChanges, closedWaiter, accountSlots, connecting, busyWorkers, idleWorkers, retired, activePool>>

\* `Downloads::set_ahead`: the pool measured another depth.
SetAhead(p, n) ==
    /\ capChanges < MaxCapChanges
    /\ n # aheadCap[p]
    /\ capChanges' = capChanges + 1
    /\ aheadCap' = [aheadCap EXCEPT ![p] = n]
    /\ SetLanes(p, HandOut([Lanes(p, taskState) EXCEPT !.cap = n]))
    /\ UNCHANGED <<taskPool, needed, closedWaiter, accountSlots, connecting, busyWorkers, idleWorkers, retired, activePool>>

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
             /\ UNCHANGED <<taskPool, free, queueHeld, ahead, waitQ, closedWaiter, accountSlots, connecting, retired, activePool>>
          \/ /\ ~(idleWorkers[p] > 0 /\ ~holdHeadroom)
             /\ spare
             /\ (~CheckAccountReserve \/ accountSlots < MaxConn)
             /\ accountSlots' = accountSlots + 1
             /\ connecting' = [connecting EXCEPT ![p] = @ + 1]
             /\ taskState' = [taskState EXCEPT ![t] = "connecting"]
             /\ UNCHANGED <<taskPool, free, queueHeld, ahead, waitQ, closedWaiter, busyWorkers, idleWorkers, retired, activePool>>

\* 4. Connection succeeds (`pool.rs:868-906`): slot moves from Connecting to Live; worker starts busy.
ConnectSucceed(t) ==
    /\ taskState[t] = "connecting"
    /\ LET p == taskPool[t]
       IN /\ connecting' = [connecting EXCEPT ![p] = @ - 1]
          /\ busyWorkers' = [busyWorkers EXCEPT ![p] = @ + 1]
          /\ taskState' = [taskState EXCEPT ![t] = "in_flight"]
          /\ UNCHANGED <<taskPool, free, queueHeld, ahead, waitQ, closedWaiter, accountSlots, idleWorkers, retired, activePool>>

\* 5. Connection fails or is cancelled (`Connecting::drop`, `pool.rs:961-969`, + `Permit::drop`).
ConnectFailOrCancel(t) ==
    /\ taskState[t] = "connecting"
    /\ LET p == taskPool[t]
           w == WorkloadOf(t)
       IN /\ connecting' = [connecting EXCEPT ![p] = @ - 1]
          /\ accountSlots' = accountSlots - 1
          /\ ReleasePermit(p, t, [taskState EXCEPT ![t] = "done"])
          /\ UNCHANGED <<taskPool, aheadCap, needed, capChanges, closedWaiter, busyWorkers, idleWorkers, retired, activePool>>

\* 6. Request completes (`Ticket::drop`): worker becomes idle (or closes if retired), then the
\*    Downloads permit goes to the next eligible waiters. In that order, so a request woken by
\*    the slot sees the worker idle; that makes it one step here.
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
          /\ ReleasePermit(p, t, [taskState EXCEPT ![t] = "done"])
          /\ UNCHANGED <<taskPool, aheadCap, needed, capChanges, closedWaiter, connecting, retired, activePool>>

\* 7. Idle connection closes on idle timeout (`Live::drop`, `pool.rs:1015-1024`).
CloseIdle(p) ==
    /\ idleWorkers[p] > 0
    /\ idleWorkers' = [idleWorkers EXCEPT ![p] = @ - 1]
    /\ accountSlots' = accountSlots - 1
    /\ UNCHANGED <<taskState, taskPool, free, queueHeld, ahead, waitQ, closedWaiter, connecting, busyWorkers, retired, activePool>>

\* 8. `Client::replace` (`client.rs:151-205`): retires activePool (closing its idle connections now),
\*    activates next pool sharing the same `Account`.
ReplacePool ==
    /\ activePool < MaxReplaces + 1
    /\ LET old == activePool
       IN /\ retired' = [retired EXCEPT ![old] = TRUE]
          /\ accountSlots' = accountSlots - idleWorkers[old]
          /\ idleWorkers' = [idleWorkers EXCEPT ![old] = 0]
          /\ activePool' = old + 1
          /\ UNCHANGED <<taskState, taskPool, free, queueHeld, ahead, waitQ, closedWaiter, connecting, busyWorkers>>

\* Valid terminal stutter so CHECK_DEADLOCK can stay enabled without false positives.
Done ==
    /\ \A t \in Tasks : taskState[t] = "done"
    /\ \A p \in Pools : idleWorkers[p] = 0 /\ busyWorkers[p] = 0 /\ connecting[p] = 0
    /\ UNCHANGED vars

Next ==
    \/ \E t \in Tasks :
           AcquirePermit(t) \/ CancelWaiting(t) \/ PickIdleOrReserve(t)
           \/ ConnectSucceed(t) \/ ConnectFailOrCancel(t) \/ FinishRequest(t) \/ Raise(t)
    \/ \E p \in Pools : CloseIdle(p) \/ \E n \in 1..TotalPermits : SetAhead(p, n)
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
        /\ aheadHeld[p] = Cardinality({t \in asAhead : HoldsPermit(t, p)})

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
        => \A p \in Pools : free[p] = TotalPermits /\ queueHeld[p] = 0 /\ aheadHeld[p] = 0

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
           => \A t \in HealthTasks :
                  HandOut([Lanes(p, taskState) EXCEPT !.q["health"] = <<t>>]).ts[t] = "has_permit"

\* Queue headroom guarantee: when only queue tasks hold or open connections on activePool
\* (no stream/health activity on any pool), queue leaves StreamHeadroom + ExpectedHealthReserve
\* slots free.
QueueRespectsHeadroom ==
    LET onlyQueue == \A t \in Tasks :
            WorkloadOf(t) # "queue" => taskState[t] \in {"idle", "done"}
    IN (onlyQueue /\ \A p \in Pools : idleWorkers[p] = 0)
           => accountSlots <= MaxConn - ExpectedQueueHeadroom

\* ---- The order in the stream lane ----

Waits(t, p) == taskPool[t] = p /\ taskState[t] = "wait_permit"

\* What a read waits for waits only while no slot is free: never for read-ahead to come in.
ReadWaitsOnlyForASlot ==
    \A p \in Pools, t \in StreamTasks \cap needed : Waits(t, p) => free[p] = 0

\* No slot lies free while `hand_out` would give it to somebody: every change that makes
\* room (a permit back, a raised need, a waiter gone, a new limit) hands out.
NoSlotLeftLying ==
    \A p \in Pools : HandOut(Lanes(p, taskState)).free = free[p]

\* Read-ahead is granted a slot only within its limit, and only when no read waits.
AheadGrants ==
    \A t \in asAhead' \ asAhead :
        LET p == taskPool'[t]
        IN /\ aheadHeld'[p] <= Max(1, aheadCap'[p])
           /\ ~\E other \in StreamTasks \cap needed' :
                 taskPool'[other] = p /\ taskState'[other] = "wait_permit"
AheadGrantsInOrder == [][AheadGrants]_vars

QueueSym == Permutations(QueueTasks)
AheadSym == QueueSym \cup Permutations(AheadTasks)

=============================================================================
