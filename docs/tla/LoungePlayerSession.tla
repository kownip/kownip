------------------------ MODULE LoungePlayerSession ------------------------
(***************************************************************************)
(* Browser-tab player lifecycle, history stack, LoungeRoot auto-enter,     *)
(* LoungeBridge join notice, and useRoomPresence (here/away/clear_item)    *)
(* across page reloads, navigation, and player stop.                       *)
(*                                                                         *)
(* Models:                                                                 *)
(*  - kow/apps/app/src/player/PlayerHost.tsx (PlayerProvider, Player)      *)
(*  - kow/apps/app/src/lounge/session.tsx (LoungeRoot, enter/claim)        *)
(*  - kow/apps/app/src/lounge/LoungeBridge.tsx (LoungeBridge)              *)
(*  - kow/apps/app/src/lounge/presence.ts (useRoomPresence)                *)
(*  - crates/playback/src/lounge/room.rs (join/here/away/clear_item)       *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets

Items == {"none", "e1", "e2"}
Routes == {"home", "title", "watch_e1", "watch_e2"}
MaxHist == 4
MaxSteps == 7

IsWatch(r) == r \in {"watch_e1", "watch_e2"}
WatchRoute(it) == IF it = "e1" THEN "watch_e1" ELSE "watch_e2"
RouteItem(r) == CASE r = "watch_e1" -> "e1"
                  [] r = "watch_e2" -> "e2"
                  [] OTHER -> "none"

VARIABLES
    history,          \* Sequence of Routes (browser tab history up to active cursor)
    returnTo,         \* Last non-watch route ("home" | "title")
    sessionItem,      \* "none" | "e1" | "e2" (mounted <Player> item)
    stopped,          \* BOOLEAN (PlayerProvider.stopped)
    roomItem,         \* "none" | "e1" | "e2" (moss Room.item_id)
    isHost,           \* BOOLEAN (whether this user is host)
    autoEntered,      \* BOOLEAN (LoungeRoot entered.auto)
    driven,           \* BOOLEAN (Player driven by room)
    watching,         \* BOOLEAN (moss Member.watching)
    attached,         \* BOOLEAN (useRoomPresence attached.current)
    joinNotice,       \* BOOLEAN (LoungeBridge notice active)
    stopLandedWatch,  \* BOOLEAN (StopPlayer left route on a /watch/* entry)
    hostClosedGhost,  \* BOOLEAN (Host stopped room's player yet roomItem remained set)
    steps             \* 0..MaxSteps

vars == <<
    history, returnTo, sessionItem, stopped, roomItem, isHost,
    autoEntered, driven, watching, attached, joinNotice,
    stopLandedWatch, hostClosedGhost, steps
>>

CurrentRoute == history[Len(history)]

WatchCount(seq) ==
    Cardinality({i \in 1..Len(seq) : IsWatch(seq[i])})

Init ==
    /\ history = <<"home">>
    /\ returnTo = "home"
    /\ sessionItem = "none"
    /\ stopped = FALSE
    /\ roomItem = "e1"
    /\ isHost = TRUE
    /\ autoEntered = FALSE
    /\ driven = FALSE
    /\ watching = FALSE
    /\ attached = FALSE
    /\ joinNotice = TRUE
    /\ stopLandedWatch = FALSE
    /\ hostClosedGhost = FALSE
    /\ steps = 0

\* User navigates between non-watch pages ("home" <-> "title"), only when NOT full-screen watching
\* (global nav shortcuts g/l/,/. are blocked while .pl[data-mode="full"] is active).
NavigateBrowse(dest) ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ ~IsWatch(CurrentRoute)
    /\ dest \in {"home", "title"}
    /\ dest # CurrentRoute
    /\ Len(history) < MaxHist
    /\ history' = Append(history, dest)
    /\ returnTo' = dest
    /\ stopped' = FALSE
    /\ UNCHANGED <<sessionItem, roomItem, isHost, autoEntered, driven, watching,
                   attached, joinNotice, stopLandedWatch, hostClosedGhost>>

\* User opens/plays an item (Play, Join, Open player, or LoungeBridge auto-open).
\* Hardened rules:
\*  - If already full-screen on the same item: claim autoEntered if matching room, no history push.
\*  - If already on ANY /watch/* route (or pending): replace top entry instead of pushing.
\*  - If on a browse route: push /watch/:id once (never leaving a second /watch/* behind).
OpenPlayer(it) ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ it \in {"e1", "e2"}
    /\ LET target == WatchRoute(it)
           alreadySameFull == CurrentRoute = target /\ sessionItem = it
           onWatch == IsWatch(CurrentRoute)
           newHist ==
               IF alreadySameFull THEN history
               ELSE IF onWatch THEN [history EXCEPT ![Len(history)] = target]
               ELSE IF Len(history) < MaxHist THEN Append(history, target)
               ELSE [history EXCEPT ![Len(history)] = target]
           newAuto == IF autoEntered /\ roomItem = it THEN FALSE ELSE autoEntered
           newDriven == (roomItem = "none") \/ (roomItem = it /\ ~newAuto)
           newWatching == (roomItem # "none" /\ roomItem = it /\ newDriven)
           newAttached == newWatching
           newNotice == (roomItem # "none" /\ (it # roomItem \/ newAuto))
       IN /\ history' = newHist
          /\ sessionItem' = it
          /\ stopped' = FALSE
          /\ autoEntered' = newAuto
          /\ driven' = newDriven
          /\ watching' = newWatching
          /\ attached' = newAttached
          /\ joinNotice' = newNotice
          /\ UNCHANGED <<returnTo, roomItem, isHost, stopLandedWatch, hostClosedGhost>>

\* User minimizes full-screen player to corner mini-player (onMinimize -> leave()).
\* Pops /watch/* back to returnTo so no /watch/* stays in the active stack.
MinimizePlayer ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ IsWatch(CurrentRoute)
    /\ sessionItem # "none"
    /\ LET popped == IF Len(history) > 1 /\ ~IsWatch(history[Len(history) - 1])
                     THEN SubSeq(history, 1, Len(history) - 1)
                     ELSE <<returnTo>>
       IN /\ history' = popped
          /\ UNCHANGED <<returnTo, sessionItem, stopped, roomItem, isHost,
                         autoEntered, driven, watching, attached, joinNotice,
                         stopLandedWatch, hostClosedGhost>>

\* User stops/closes the player (Escape -> Close, Back button, or mini-player Close).
\* Hardened rules:
\*  - If on /watch/*: pops back; if previous entry were /watch/* or none, replaces to returnTo.
\*  - If attached & host on roomItem: sends clear_item so roomItem becomes "none".
\*  - Otherwise sends away so watching becomes FALSE.
StopPlayer ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ sessionItem # "none"
    /\ LET onWatch == IsWatch(CurrentRoute)
           wasRoomItem == (roomItem # "none" /\ sessionItem = roomItem)
           sendsClear == attached /\ wasRoomItem /\ isHost
           newRoomItem == IF sendsClear THEN "none" ELSE roomItem
           newHist ==
               IF ~onWatch THEN history
               ELSE IF Len(history) > 1 /\ ~IsWatch(history[Len(history) - 1])
                    THEN SubSeq(history, 1, Len(history) - 1)
                    ELSE <<returnTo>>
           landedWatch == IsWatch(newHist[Len(newHist)])
           ghost == isHost /\ wasRoomItem /\ (newRoomItem # "none")
       IN /\ history' = newHist
          /\ sessionItem' = "none"
          /\ stopped' = FALSE
          /\ roomItem' = newRoomItem
          /\ driven' = FALSE
          /\ watching' = FALSE
          /\ attached' = FALSE
          /\ joinNotice' = (newRoomItem # "none")
          /\ stopLandedWatch' = (stopLandedWatch \/ landedWatch)
          /\ hostClosedGhost' = (hostClosedGhost \/ ghost)
          /\ UNCHANGED <<returnTo, isHost, autoEntered>>

\* Browser page reload at CurrentRoute!
\* LoungeRoot auto-enters with auto = TRUE.
\* Hardened rule:
\*  - If reloading on /watch/:id where id = roomItem: PlayerProvider auto-claims (auto -> FALSE),
\*    driven = TRUE, useRoomPresence sends `here` -> watching = TRUE, attached = TRUE, no Join notice.
\*  - If reloading on a browse route ("home" | "title"): auto stays TRUE, no player opens,
\*    watching = FALSE, Join notice shows if roomItem # "none".
ReloadPage ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ LET r == CurrentRoute
           rItem == RouteItem(r)
           onRoomWatch == IsWatch(r) /\ roomItem # "none" /\ rItem = roomItem
           newAuto == IF onRoomWatch THEN FALSE ELSE TRUE
           newSession == IF IsWatch(r) THEN rItem ELSE "none"
           newDriven == IF newSession = "none" THEN FALSE
                        ELSE (roomItem = "none") \/ (roomItem = newSession /\ ~newAuto)
           newWatching == (newSession # "none" /\ roomItem # "none" /\ roomItem = newSession /\ newDriven)
           newAttached == newWatching
           newNotice == (roomItem # "none" /\ (newSession # roomItem \/ newAuto))
       IN /\ sessionItem' = newSession
          /\ stopped' = FALSE
          /\ autoEntered' = newAuto
          /\ driven' = newDriven
          /\ watching' = newWatching
          /\ attached' = newAttached
          /\ joinNotice' = newNotice
          /\ UNCHANGED <<history, returnTo, roomItem, isHost, stopLandedWatch, hostClosedGhost>>

\* Host picks a new title (set_item -> room switches to e1 or e2).
HostSetItem(it) ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ isHost
    /\ it \in {"e1", "e2"}
    /\ it # roomItem
    /\ LET target == WatchRoute(it)
           onWatch == IsWatch(CurrentRoute)
           newHist ==
               IF onWatch THEN [history EXCEPT ![Len(history)] = target]
               ELSE IF Len(history) < MaxHist THEN Append(history, target)
               ELSE [history EXCEPT ![Len(history)] = target]
       IN /\ roomItem' = it
          /\ history' = newHist
          /\ sessionItem' = it
          /\ stopped' = FALSE
          /\ autoEntered' = FALSE
          /\ driven' = TRUE
          /\ watching' = TRUE
          /\ attached' = TRUE
          /\ joinNotice' = FALSE
          /\ UNCHANGED <<returnTo, isHost, stopLandedWatch, hostClosedGhost>>

\* Switch role between host and guest (models both host and guest sessions).
SwitchRole ==
    /\ steps = 0
    /\ isHost' = ~isHost
    /\ steps' = steps + 1
    /\ UNCHANGED <<history, returnTo, sessionItem, stopped, roomItem,
                   autoEntered, driven, watching, attached, joinNotice,
                   stopLandedWatch, hostClosedGhost>>

Done ==
    /\ steps = MaxSteps
    /\ UNCHANGED vars

Next ==
    \/ NavigateBrowse("home") \/ NavigateBrowse("title")
    \/ OpenPlayer("e1") \/ OpenPlayer("e2")
    \/ MinimizePlayer
    \/ StopPlayer
    \/ ReloadPage
    \/ HostSetItem("e1") \/ HostSetItem("e2")
    \/ SwitchRole
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Invariants ----

TypeOK ==
    /\ Len(history) \in 1..MaxHist
    /\ returnTo \in {"home", "title"}
    /\ sessionItem \in Items
    /\ stopped \in BOOLEAN
    /\ roomItem \in Items
    /\ isHost \in BOOLEAN
    /\ autoEntered \in BOOLEAN
    /\ driven \in BOOLEAN
    /\ watching \in BOOLEAN
    /\ attached \in BOOLEAN
    /\ joinNotice \in BOOLEAN

\* 1. Each browser tab has at most one /watch/* entry in its active history stack.
AtMostOneWatchOnHistory ==
    WatchCount(history) <= 1

\* 2. Reloading or opening /watch/:id for the room's active title is ALWAYS driven & watching,
\*    never stuck Idle with autoEntered=TRUE or a Join notice over your own player.
WatchRoomItemAlwaysDrivenAndWatching ==
    (IsWatch(CurrentRoute) /\ roomItem # "none" /\ RouteItem(CurrentRoute) = roomItem /\ sessionItem = roomItem)
        => (driven /\ watching /\ ~autoEntered /\ ~joinNotice)

\* 3. Stopping the player ALWAYS leaves /watch/* in one step (never lands on another player).
StopLeavesWatchInOneStep ==
    ~stopLandedWatch

\* 4. When the host stops the player of the room's title, the room clears its title (no ghost room).
HostStopClearsRoom ==
    ~hostClosedGhost

=============================================================================
