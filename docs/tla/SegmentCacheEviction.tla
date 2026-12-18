------------------------ MODULE SegmentCacheEviction ------------------------
(***************************************************************************)
(* What the Usenet segment cache (crates/usenet/src/reader/cache.rs) lets  *)
(* go of when it is full, while two readers play one file: a leader (a    *)
(* transcode's ffmpeg) and a trailer (the remux) at most Gap articles      *)
(* behind, which may step back Back articles (it re-reads the start of a  *)
(* segment the last one read past). A third reader read near the start    *)
(* and stopped (a probe, an index read): its window stays scheduled.      *)
(*                                                                         *)
(* Articles are 1..N; a reader's pos is the next article it reads. A read *)
(* of an article in memory is a hit; any other read fetches it from the   *)
(* provider and keeps it, letting go of one article first when memory    *)
(* holds Cap. `order` is memory, least recently used first.               *)
(*                                                                         *)
(* Policy "readers" is the code (`Memory::evict`, `next_read`,            *)
(* `SegmentReader::set_pos`): a reader claims the articles from its pos   *)
(* to the end of its window, or as far again as it has read in order      *)
(* since its window last reset (`run`), whichever is further; with        *)
(* Reach = FALSE every reader claims the whole file after it. The victim  *)
(* is the least recently used article no reader claims, else the one the  *)
(* claiming readers reach last.                                           *)
(* Policy "blind" is the quick_cache it replaced, cut down to what        *)
(* matters here: once full, a new article enters a probation area (one    *)
(* article) and is the first to go unless it was read again.              *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS N, Cap, Gap, Back, MaxBacks, Window, Stale, Policy, Reach

Articles == 1..N
Max(a, b) == IF a > b THEN a ELSE b

VARIABLES
    pos,       \* "lead" / "trail" -> next article to read (N + 1: done)
    run,       \* "trail" -> the article its in-order run began at
    order,     \* memory, least recently used first
    reread,    \* articles read again since they were kept (blind only)
    fetches,   \* article -> provider fetches
    backs      \* step-backs so far

vars == <<pos, run, order, reread, fetches, backs>>

InMemory == {order[i] : i \in 1..Len(order)}

\* The articles each reader claims: [from, until).
Claims ==
    LET leadFrom == pos["lead"]
        trailFrom == pos["trail"]
        \* The leader has read in order from article 1.
        leadUntil == IF Reach THEN Max(leadFrom + Window, 2 * leadFrom - 1) ELSE N + 1
        trailUntil == IF Reach
                        THEN Max(trailFrom + Window, trailFrom + (trailFrom - run))
                        ELSE N + 1
        staleUntil == IF Reach THEN Stale + Window ELSE N + 1
    IN {<<leadFrom, leadUntil>>, <<trailFrom, trailUntil>>}
       \cup (IF Stale > 0 THEN {<<Stale, staleUntil>>} ELSE {})

Claimed(a) == {c \in Claims : c[1] <= a /\ a < c[2]}

\* Distance from the nearest claiming reader.
Distance(a) ==
    CHOOSE d \in 0..N : /\ \E c \in Claimed(a) : d = a - c[1]
                        /\ \A c \in Claimed(a) : d <= a - c[1]

IndexOf(a) == CHOOSE i \in 1..Len(order) : order[i] = a

Victim ==
    IF Policy = "blind"
      THEN LET cold == {a \in InMemory : a \notin reread}
           IN IF cold # {}
                \* The probation area: the newest article not read again.
                THEN CHOOSE a \in cold : \A b \in cold : IndexOf(b) <= IndexOf(a)
                ELSE order[1]
      ELSE LET free == {a \in InMemory : Claimed(a) = {}}
           IN IF free # {}
                THEN CHOOSE a \in free : \A b \in free : IndexOf(a) <= IndexOf(b)
                ELSE CHOOSE a \in InMemory :
                        \A b \in InMemory :
                            \/ Distance(b) < Distance(a)
                            \/ Distance(b) = Distance(a) /\ IndexOf(a) <= IndexOf(b)

Remove(s, a) == SelectSeq(s, LAMBDA x : x # a)

\* Read article a: a hit moves it to most recent, a miss fetches and keeps it.
Read(a) ==
    IF a \in InMemory
      THEN /\ order' = Append(Remove(order, a), a)
           /\ reread' = reread \cup {a}
           /\ UNCHANGED fetches
      ELSE /\ fetches' = [fetches EXCEPT ![a] = @ + 1]
           /\ reread' = reread \ {a}
           /\ order' = Append(IF Len(order) = Cap THEN Remove(order, Victim) ELSE order, a)

Init ==
    /\ pos = [r \in {"lead", "trail"} |-> 1]
    /\ run = 1
    /\ order = <<>>
    /\ reread = {}
    /\ fetches = [a \in Articles |-> 0]
    /\ backs = 0

Lead ==
    /\ pos["lead"] <= N
    /\ pos["lead"] - pos["trail"] < Gap
    /\ Read(pos["lead"])
    /\ pos' = [pos EXCEPT !["lead"] = @ + 1]
    /\ UNCHANGED <<run, backs>>

Trail ==
    /\ pos["trail"] < pos["lead"]
    /\ Read(pos["trail"])
    /\ pos' = [pos EXCEPT !["trail"] = @ + 1]
    /\ UNCHANGED <<run, backs>>

\* The remux re-reads the last Back articles of what it read since its window
\* last reset; its window resets there.
StepBack ==
    /\ backs < MaxBacks
    /\ pos["trail"] - run > Back
    /\ pos' = [pos EXCEPT !["trail"] = @ - Back]
    /\ run' = pos["trail"] - Back
    /\ backs' = backs + 1
    /\ UNCHANGED <<order, reread, fetches>>

Next == Lead \/ Trail \/ StepBack

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ pos \in [{"lead", "trail"} -> 1..N + 1]
    /\ run \in 1..N
    /\ InMemory \subseteq Articles
    /\ fetches \in [Articles -> 0..3]

\* Never more than Cap articles kept.
WithinBound == Len(order) <= Cap

\* The readers fetch each article once over the whole play.
FetchedOnce == \A a \in Articles : fetches[a] <= 1

=============================================================================
