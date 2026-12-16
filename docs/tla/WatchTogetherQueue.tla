------------------------- MODULE WatchTogetherQueue -------------------------
(***************************************************************************)
(* The queue of a room: adds, requests and their answers, remove,          *)
(* move, the "Who can add titles" rule, what follows a title that ended    *)
(* (the queue's head first, else the first suggestion), the countdown and  *)
(* its share prompt, Play now, and the suggestion list.                    *)
(*                                                                         *)
(* Models crates/playback/src/watch_together/room.rs: Room::handle         *)
(* (prune_requests after each event), queue_route, queue_add, push_entry,  *)
(* requeue_next, push_request, request_answer, queue_remove, queue_move,   *)
(* prune_requests, advance_to, next_queued, next_decision, cancel_next,    *)
(* next_now, switch_item, apply_item, set_settings (auto_next,             *)
(* queue_adds), the Event::Suggested and Event::QueueDrop arms, join (a   *)
(* user who comes back drops up_next and asks for the next title) and      *)
(* leave_ended (Play after the end, a seek back); and                      *)
(* crates/playback/src/watch_together/actor.rs: Actor::process (one piece  *)
(* of work and all it causes, then the suggestions, before the next        *)
(* message), Actor::next_events, Actor::queue_add, Actor::set_item,        *)
(* Actor::suggest_event.                                                   *)
(*                                                                         *)
(* The actor is one task: it handles a message, every NeedNext it causes,  *)
(* and the suggestion refresh before it reads the next message. The model *)
(* keeps that order with the flags needNext and needSuggest: no client     *)
(* action runs while one is set.                                           *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS MaxSteps, QueueMax, PerUser, SuggestMax

Host == "h"
Member == "m"
Users == {Host, Member}
Start == "s"                    \* the title the room plays at first
Titles == <<"a", "b", "c">>     \* titles anyone can queue, in suggestion order
TitleSet == {Titles[i] : i \in 1..Len(Titles)}
AllTitles == TitleSet \cup {Start}
MemberNoAccess == {"b"}         \* the member has no own access to "b"
Rules == {"host", "ask", "anyone"}

VARIABLES
    phase,          \* "playing" (Waiting/Paused/Playing) | "ended"
    current,        \* the room's title
    currentEntry,   \* the queue entry the room switched to, 0 for none
    queue,          \* Seq of [id, item, by]
    nextId,         \* Room.next_entry_id
    requests,       \* set of [id, item, by]
    nextReq,        \* Room.next_request_id
    rule,           \* settings.queue_adds
    autoNext,       \* settings.auto_next
    memberIn,       \* the member is in the room
    hostNoAccess,   \* titles the host lost own access to
    noFile,         \* titles that lost their file (Deps::item_file is None)
    upKind,         \* up_next: "none" | "countdown" | "prompt"
    upItem,         \* up_next.item.item_id
    upEntry,        \* up_next.queue_entry, 0 for a suggestion
    suggested,      \* Seq of titles (Room.suggested)
    suggestKey,     \* Actor.suggest_key: <<current, entry ids>>
    needNext,       \* Work::NeedNext waits in the actor
    lost,           \* ghost: entry ids that left the queue other than by a switch, a remove or a drop
    badAdd,         \* ghost: a member's add went in under a rule that does not let it
    steps

vars == <<phase, current, currentEntry, queue, nextId, requests, nextReq, rule,
          autoNext, memberIn, hostNoAccess, noFile, upKind, upItem, upEntry, suggested,
          suggestKey, needNext, lost, badAdd, steps>>

Ids(q) == {q[i].id : i \in 1..Len(q)}
Queued(q) == {q[i].item : i \in 1..Len(q)}
Without(q, id) == SelectSeq(q, LAMBDA e : e.id # id)
SetToSeq(S) == CHOOSE s \in [1..Cardinality(S) -> S] : \A i, j \in 1..Cardinality(S) : i # j => s[i] # s[j]
Key == <<current, [i \in 1..Len(queue) |-> queue[i].id]>>
NeedSuggest == Key # suggestKey

OwnAccess(u, t) == IF u = Host THEN t \notin hostNoAccess ELSE t \notin MemberNoAccess

\* Deps::suggest: titles in a fixed order that are not the current title, not
\* queued, that the host can open and that have a file (CatalogDeps::usable).
SuggestFor(cur, q) ==
    LET ok == SelectSeq(Titles, LAMBDA t : t # cur /\ t \notin Queued(q) /\ t \notin hostNoAccess
                                           /\ t \notin noFile)
    IN SubSeq(ok, 1, IF Len(ok) < SuggestMax THEN Len(ok) ELSE SuggestMax)

Idle == ~needNext /\ ~NeedSuggest /\ steps < MaxSteps

\* Out::NeedNext from requeue_next: a countdown for a title that is not the
\* queue's head gives way to it; a room that waits with no countdown starts on
\* the first title queued.
Requeue(q, kind, entry) ==
    IF phase = "ended" /\ autoNext
       /\ \/ kind # "none" /\ q # <<>> /\ entry # q[1].id
          \/ kind = "none" /\ Len(q) = 1
    THEN [kind |-> "none", need |-> TRUE]
    ELSE [kind |-> kind, need |-> FALSE]

\* Room::prune_requests, run after every event.
Prune(rs, r, in) == IF r # "ask" THEN {} ELSE {x \in rs : x.by = Host \/ in}

Init ==
    /\ phase = "playing"
    /\ current = Start
    /\ currentEntry = 0
    /\ queue = <<>>
    /\ nextId = 1
    /\ requests = {}
    /\ nextReq = 1
    /\ rule \in Rules
    /\ autoNext = TRUE
    /\ memberIn = TRUE
    /\ hostNoAccess = {}
    /\ noFile = {}
    /\ upKind = "none" /\ upItem = Start /\ upEntry = 0
    /\ suggested = SuggestFor(Start, <<>>)
    /\ suggestKey = <<Start, <<>>>>
    /\ needNext = FALSE
    /\ lost = {}
    /\ badAdd = FALSE
    /\ steps = 0

\* push_entry: no twice, at most QueueMax, Next at the front, End at the back.
Push(u, t, at) ==
    /\ t \notin Queued(queue)
    /\ Len(queue) < QueueMax
    /\ LET e == [id |-> nextId, item |-> t, by |-> u]
           q == IF at = "next" THEN <<e>> \o queue ELSE Append(queue, e)
           r == Requeue(q, upKind, upEntry)
       IN /\ queue' = q
          /\ nextId' = nextId + 1
          /\ suggested' = SelectSeq(suggested, LAMBDA s : s # t)
          /\ upKind' = r.kind
          /\ needNext' = r.need

\* Actor::queue_add, then queue_route and push_entry / push_request in the room.
QueueAdd(u, t, at) ==
    /\ Idle
    /\ u = Host \/ memberIn
    /\ t \in TitleSet
    /\ t \notin noFile                \* Actor::queue_add: "no_file"
    /\ OwnAccess(u, t)
    /\ \/ /\ u = Host \/ (rule = "anyone" /\ at \in {"end", "request"})
          /\ Push(u, t, at)
          /\ badAdd' = (badAdd \/ (u = Member /\ rule # "anyone"))
          /\ UNCHANGED <<requests, nextReq>>
       \/ /\ u = Member /\ rule = "ask" /\ at = "request"
          /\ t \notin Queued(queue)
          /\ ~\E x \in requests : x.by = u /\ x.item = t
          /\ Cardinality({x \in requests : x.by = u}) < PerUser
          /\ requests' = requests \cup {[id |-> nextReq, item |-> t, by |-> u]}
          /\ nextReq' = nextReq + 1
          /\ UNCHANGED <<queue, nextId, suggested, upKind, needNext, badAdd>>
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, rule, autoNext, memberIn, hostNoAccess, noFile,
                   upItem, upEntry, suggestKey>>

\* request_answer: the host accepts (append, added by the requester) or declines.
Answer ==
    /\ Idle
    /\ \E x \in requests, accept \in BOOLEAN :
        \/ /\ ~accept \/ x.item \in Queued(queue)
           /\ requests' = requests \ {x}
           /\ UNCHANGED <<queue, nextId, suggested, upKind, needNext>>
        \/ /\ accept /\ x.item \notin Queued(queue)
           /\ Push(x.by, x.item, "end")
           /\ requests' = Prune(requests \ {x}, rule, memberIn)
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, nextReq, rule, autoNext, memberIn,
                   hostNoAccess, noFile, upItem, upEntry, suggestKey, badAdd>>

\* queue_remove: the host removes any entry, a member only their own. Removing
\* the entry that counts down asks for the next title.
Remove ==
    /\ Idle
    /\ \E i \in 1..Len(queue), u \in Users :
        /\ u = Host \/ (memberIn /\ queue[i].by = u)
        /\ LET id == queue[i].id
               counts == upKind # "none" /\ upEntry = id
           IN /\ queue' = Without(queue, id)
              /\ upKind' = IF counts THEN "none" ELSE upKind
              /\ needNext' = (counts /\ phase = "ended")
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, nextId, requests, nextReq, rule, autoNext,
                   memberIn, hostNoAccess, noFile, upItem, upEntry, suggested, suggestKey, badAdd>>

\* queue_move: the host only; then requeue_next. A move to the entry's own
\* place is a move too: requeue_next runs after it.
Move ==
    /\ Idle
    /\ \E i \in 1..Len(queue), to \in 1..Len(queue) :
        /\ LET e == queue[i]
               rest == Without(queue, e.id)
               q == SubSeq(rest, 1, to - 1) \o <<e>> \o SubSeq(rest, to, Len(rest))
               r == Requeue(q, upKind, upEntry)
           IN /\ queue' = q
              /\ upKind' = r.kind
              /\ needNext' = r.need
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, nextId, requests, nextReq, rule, autoNext,
                   memberIn, hostNoAccess, noFile, upItem, upEntry, suggested, suggestKey, badAdd>>

\* set_settings: queue_adds, and auto_next (off ends the countdown).
SetRule ==
    /\ Idle
    /\ \E r \in Rules \ {rule} :
        /\ rule' = r
        /\ requests' = Prune(requests, r, memberIn)
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, queue, nextId, nextReq, autoNext, memberIn,
                   hostNoAccess, noFile, upKind, upItem, upEntry, suggested, suggestKey, needNext, badAdd>>

ToggleAutoNext ==
    /\ Idle
    /\ autoNext' = ~autoNext
    /\ upKind' = IF autoNext THEN "none" ELSE upKind
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, queue, nextId, requests, nextReq, rule, memberIn,
                   hostNoAccess, noFile, upItem, upEntry, suggested, suggestKey, needNext, badAdd>>

\* The member leaves or comes back; their requests go with them. Room::join
\* of a user who was not in the room drops up_next and asks Out::NeedNext
\* (who lacks access to the next title changed).
MemberLeaveOrJoin ==
    /\ Idle
    /\ memberIn' = ~memberIn
    /\ requests' = Prune(requests, rule, ~memberIn)
    /\ IF ~memberIn /\ upKind # "none"
       THEN /\ upKind' = "none"
            /\ needNext' = TRUE
       ELSE UNCHANGED <<upKind, needNext>>
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, queue, nextId, nextReq, rule, autoNext,
                   hostNoAccess, noFile, upItem, upEntry, suggested, suggestKey, badAdd>>

\* The host loses own access to a queued title (a library access change).
RevokeHostAccess ==
    /\ Idle
    /\ hostNoAccess = {}
    /\ \E t \in TitleSet : hostNoAccess' = {t}
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, queue, nextId, requests, nextReq, rule, autoNext,
                   memberIn, noFile, upKind, upItem, upEntry, suggested, suggestKey, needNext, badAdd>>

\* A title loses its file (a library change): Deps::item_file is None for it.
FileGone ==
    /\ Idle
    /\ noFile = {}
    /\ \E t \in TitleSet : noFile' = {t}
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, queue, nextId, requests, nextReq, rule, autoNext,
                   memberIn, hostNoAccess, upKind, upItem, upEntry, suggested, suggestKey, needNext,
                   badAdd>>

\* Play after the end, or a seek back (Room::play, Room::seek, leave_ended):
\* the room leaves Ended; up_next goes; the queue stays.
LeaveEnded ==
    /\ Idle
    /\ phase = "ended"
    /\ phase' = "playing"
    /\ upKind' = "none"
    /\ steps' = steps + 1
    /\ UNCHANGED <<current, currentEntry, queue, nextId, requests, nextReq, rule, autoNext, memberIn,
                   hostNoAccess, noFile, upItem, upEntry, suggested, suggestKey, needNext, badAdd>>

\* tick -> end_item: the title ends; Out::NeedNext.
EndItem ==
    /\ Idle
    /\ phase = "playing"
    /\ phase' = "ended"
    /\ needNext' = TRUE
    /\ steps' = steps + 1
    /\ UNCHANGED <<current, currentEntry, queue, nextId, requests, nextReq, rule, autoNext, memberIn,
                   hostNoAccess, noFile, upKind, upItem, upEntry, suggested, suggestKey, badAdd>>

\* Actor::next_events then advance_to: the queue's head, else the first
\* suggestion. A head with no file goes (Event::QueueDrop, in any phase) and
\* the next entry is tried. A head the host cannot watch goes, and the actor
\* looks again.
ActorNext ==
    /\ needNext
    /\ IF queue # <<>> /\ queue[1].item \in noFile
       THEN /\ queue' = Tail(queue)
            /\ UNCHANGED <<needNext, upKind, upItem, upEntry>>
       ELSE IF phase # "ended" \/ ~autoNext
       THEN /\ needNext' = FALSE
            /\ UNCHANGED <<queue, upKind, upItem, upEntry>>
       ELSE IF queue # <<>>
       THEN LET e == queue[1] IN
            IF e.item \in hostNoAccess
            THEN /\ queue' = Tail(queue)
                 /\ needNext' = TRUE
                 /\ UNCHANGED <<upKind, upItem, upEntry>>
            ELSE /\ upKind' = IF memberIn /\ e.item \in MemberNoAccess THEN "prompt" ELSE "countdown"
                 /\ upItem' = e.item
                 /\ upEntry' = e.id
                 /\ needNext' = FALSE
                 /\ UNCHANGED <<queue>>
       ELSE LET s == SuggestFor(current, queue) IN
            /\ needNext' = FALSE
            /\ IF s = <<>>
               THEN UNCHANGED <<upKind, upItem, upEntry>>
               ELSE /\ upKind' = IF memberIn /\ s[1] \in MemberNoAccess THEN "prompt" ELSE "countdown"
                    /\ upItem' = s[1]
                    /\ upEntry' = 0
            /\ UNCHANGED <<queue>>
    /\ UNCHANGED <<phase, current, currentEntry, nextId, requests, nextReq, rule, autoNext, memberIn,
                   hostNoAccess, noFile, suggested, suggestKey, badAdd, steps>>

\* Actor::suggest_event and the Event::Suggested arm: new suggestions when the
\* title or the queue changed; the room keeps none that is queued.
ActorSuggest ==
    /\ ~needNext
    /\ NeedSuggest
    /\ suggestKey' = Key
    /\ suggested' = SelectSeq(SuggestFor(current, queue), LAMBDA t : t \notin Queued(queue))
    /\ UNCHANGED <<phase, current, currentEntry, queue, nextId, requests, nextReq, rule, autoNext,
                   memberIn, hostNoAccess, noFile, upKind, upItem, upEntry, needNext, badAdd, steps>>

\* next_decision on the share prompt: Share starts the countdown, Stop ends it.
HostDecide ==
    /\ Idle
    /\ phase = "ended" /\ upKind = "prompt"
    /\ \E share \in BOOLEAN : upKind' = IF share THEN "countdown" ELSE "none"
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, queue, nextId, requests, nextReq, rule, autoNext,
                   memberIn, hostNoAccess, noFile, upItem, upEntry, suggested, suggestKey, needNext, badAdd>>

\* cancel_next: Stop on the countdown. The entry stays in the queue.
CancelNext ==
    /\ Idle
    /\ phase = "ended" /\ upKind # "none"
    /\ upKind' = "none"
    /\ steps' = steps + 1
    /\ UNCHANGED <<phase, current, currentEntry, queue, nextId, requests, nextReq, rule, autoNext,
                   memberIn, hostNoAccess, noFile, upItem, upEntry, suggested, suggestKey, needNext, badAdd>>

\* tick (countdown due, auto_next on) or next_now -> switch_item: the room
\* plays the up-next title; its queue entry goes.
Switch ==
    /\ Idle
    /\ phase = "ended" /\ upKind = "countdown" /\ autoNext
    /\ current' = upItem
    /\ currentEntry' = upEntry
    /\ queue' = IF upEntry # 0 THEN Without(queue, upEntry) ELSE queue
    /\ phase' = "playing"
    /\ upKind' = "none"
    /\ suggested' = <<>>
    /\ steps' = steps + 1
    /\ UNCHANGED <<nextId, requests, nextReq, rule, autoNext, memberIn, hostNoAccess, noFile,
                   upItem, upEntry, suggestKey, needNext, badAdd>>

\* Actor::set_item then set_item / apply_item (Play now): the queue stays,
\* except an entry of the title that now plays.
PlayNow ==
    /\ Idle
    /\ \E t \in TitleSet :
        /\ t # current
        /\ t \notin noFile                \* Actor::set_item: "no_file"
        /\ OwnAccess(Host, t)
        /\ ~(memberIn /\ t \in MemberNoAccess)   \* else pending_item (WatchTogetherMembership)
        /\ current' = t
        /\ queue' = SelectSeq(queue, LAMBDA e : e.item # t)
    /\ currentEntry' = 0
    /\ phase' = "playing"
    /\ upKind' = "none"
    /\ suggested' = <<>>
    /\ steps' = steps + 1
    /\ UNCHANGED <<nextId, requests, nextReq, rule, autoNext, memberIn, hostNoAccess, noFile,
                   upItem, upEntry, suggestKey, needNext, badAdd>>

\* Ghost: an entry that left the queue in a step other than a switch to it, a
\* remove, Play now of its title, or the drop of a head the host cannot watch
\* or that has no file.
Track(A, allowed(_)) ==
    /\ A
    /\ lost' = lost \cup {id \in Ids(queue) \ Ids(queue') : ~allowed(id)}

Next ==
    \/ \E u \in Users, t \in TitleSet, at \in {"next", "end", "request"} :
          Track(QueueAdd(u, t, at), LAMBDA id : FALSE)
    \/ Track(Answer, LAMBDA id : FALSE)
    \/ Track(Remove, LAMBDA id : TRUE)
    \/ Track(Move, LAMBDA id : FALSE)
    \/ Track(SetRule, LAMBDA id : FALSE)
    \/ Track(ToggleAutoNext, LAMBDA id : FALSE)
    \/ Track(MemberLeaveOrJoin, LAMBDA id : FALSE)
    \/ Track(RevokeHostAccess, LAMBDA id : FALSE)
    \/ Track(FileGone, LAMBDA id : FALSE)
    \/ Track(LeaveEnded, LAMBDA id : FALSE)
    \/ Track(EndItem, LAMBDA id : FALSE)
    \/ Track(ActorNext, LAMBDA id : queue[1].id = id /\ queue[1].item \in hostNoAccess \cup noFile)
    \/ Track(ActorSuggest, LAMBDA id : FALSE)
    \/ Track(HostDecide, LAMBDA id : FALSE)
    \/ Track(CancelNext, LAMBDA id : FALSE)
    \/ Track(Switch, LAMBDA id : id = upEntry)
    \/ Track(PlayNow, LAMBDA id : \E i \in 1..Len(queue) : queue[i].id = id /\ queue[i].item = current')

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
\* Invariants

Entry == [id : 1..(MaxSteps + 1), item : TitleSet, by : Users]

TypeOK ==
    /\ phase \in {"playing", "ended"}
    /\ current \in AllTitles
    /\ queue \in Seq(Entry)
    /\ requests \subseteq Entry
    /\ rule \in Rules
    /\ upKind \in {"none", "countdown", "prompt"}
    /\ needNext \in BOOLEAN

\* A title is in the queue at most once, and the queue has a cap.
QueueNoDuplicate ==
    /\ Cardinality(Queued(queue)) = Len(queue)
    /\ Cardinality(Ids(queue)) = Len(queue)
QueueBounded == Len(queue) <= QueueMax

\* Requests exist only under "Ask the host", only from members in the room,
\* at most PerUser for each.
RequestsOnlyUnderAsk ==
    /\ requests # {} => rule = "ask"
    /\ \A x \in requests : x.by = Member /\ memberIn
    /\ Cardinality({x \in requests : x.by = Member}) <= PerUser

\* A member's add goes into the queue only under "Anyone adds" (or through
\* the host's Accept).
MemberAddsOnlyAsAllowed == ~badAdd

\* Spotify order: once the actor is done, a countdown or prompt in a room
\* with a queue is for the queue's head, never for a suggestion or a later entry.
QueuedTitlePlaysFirst ==
    (~needNext /\ upKind # "none" /\ queue # <<>>) => upEntry = queue[1].id

\* An entry leaves the queue only when the room switches to it, when someone
\* removes it, when Play now starts its title, when the host can no longer
\* watch it, or when its title has no file. Stop keeps it.
NoEntryLost == lost = {}

\* The entry the room switched to is no longer queued.
PlayedEntryLeavesQueue == currentEntry # 0 => currentEntry \notin Ids(queue)

\* Once the actor is done, the suggestions hold no queued title and not the
\* current one.
SuggestionsNeverQueued ==
    (~needNext /\ ~NeedSuggest) =>
        \A i \in 1..Len(suggested) : suggested[i] \notin Queued(queue) /\ suggested[i] # current

\* Once the actor is done, a countdown or prompt for a queue entry is for an
\* entry that is still queued.
CountdownEntryStillQueued ==
    (~needNext /\ upKind # "none" /\ upEntry # 0) => upEntry \in Ids(queue)

\* With auto_next off nothing counts down.
AutoNextOffNoCountdown == ~autoNext => upKind = "none"

\* A countdown exists only at the end of a title.
CountdownOnlyWhenEnded == upKind # "none" => phase = "ended"
=============================================================================
