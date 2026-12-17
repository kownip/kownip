-------------------- MODULE WatchTogetherPlayerSession ---------------------
(***************************************************************************)
(* Browser-tab player lifecycle, history stack, WatchTogetherRoot          *)
(* auto-enter, WatchTogetherBridge join notice, and useRoomPresence        *)
(* (here/away/clear_item) across page reloads, navigation, and player      *)
(* stop.                                                                   *)
(*                                                                         *)
(* Models:                                                                 *)
(*  - kow/apps/app/src/player/PlayerHost.tsx (PlayerProvider, Player,      *)
(*    play: the stage path while the Watch Together page shows the room    *)
(*    title)                                                               *)
(*  - kow/apps/app/src/watch-together/session.tsx (WatchTogetherRoot,      *)
(*    enter/claim)                                                         *)
(*  - kow/apps/app/src/watch-together/WatchTogetherBridge.tsx              *)
(*    (WatchTogetherBridge)                                                *)
(*  - kow/apps/app/src/watch-together/presence.ts (useRoomPresence)        *)
(*  - crates/playback/src/watch_together/room.rs                           *)
(*    (join/here/away/clear_item)                                          *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets

Items == {"none", "e1", "e2"}
\* "watch_together": the Watch Together page (#/watch-together) in a room. Its stage (StageSlot) shows the room's title.
Routes == {"home", "title", "watch_together", "watch_e1", "watch_e2"}
MaxHist == 4
MaxSteps == 7

IsWatch(r) == r \in {"watch_e1", "watch_e2"}
WatchRoute(it) == IF it = "e1" THEN "watch_e1" ELSE "watch_e2"
RouteItem(r) == CASE r = "watch_e1" -> "e1"
                  [] r = "watch_e2" -> "e2"
                  [] OTHER -> "none"

VARIABLES
    history,          \* Sequence of Routes (browser tab history up to active cursor)
    returnTo,         \* Last non-watch route ("home" | "title" | "watch_together")
    sessionItem,      \* "none" | "e1" | "e2" (mounted <Player> item)
    stopped,          \* BOOLEAN (PlayerProvider.stopped)
    roomItem,         \* "none" | "e1" | "e2" (moss Room.item_id)
    isHost,           \* BOOLEAN (whether this user is host)
    autoEntered,      \* BOOLEAN (WatchTogetherRoot entered.auto)
    driven,           \* BOOLEAN (Player driven by room)
    watching,         \* BOOLEAN (moss Member.watching)
    attached,         \* BOOLEAN (useRoomPresence attached.current)
    joinNotice,       \* BOOLEAN (WatchTogetherBridge notice active)
    stopLandedWatch,  \* BOOLEAN (StopPlayer left route on a /watch/* entry)
    hostClosedGhost,  \* BOOLEAN (Host stopped room's player yet roomItem remained set)
    roomStopMissedWatchTogether, \* BOOLEAN (Stopping the room's title on /watch/* landed somewhere other than "watch_together")
    backDisrupted,    \* BOOLEAN (Back from the room's title on /watch/* ended the stream, cleared the room or missed "watch_together")
    steps             \* 0..MaxSteps

vars == <<
    history, returnTo, sessionItem, stopped, roomItem, isHost,
    autoEntered, driven, watching, attached, joinNotice,
    stopLandedWatch, hostClosedGhost, roomStopMissedWatchTogether, backDisrupted, steps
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
    /\ roomStopMissedWatchTogether = FALSE
    /\ backDisrupted = FALSE
    /\ steps = 0

\* User navigates between non-watch pages ("home" <-> "title"), only when NOT full-screen watching
\* (global nav shortcuts g/l/,/. are blocked while .pl[data-mode="full"] is active).
NavigateBrowse(dest) ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ ~IsWatch(CurrentRoute)
    /\ dest \in {"home", "title", "watch_together"}
    /\ dest # CurrentRoute
    /\ Len(history) < MaxHist
    /\ history' = Append(history, dest)
    /\ returnTo' = dest
    /\ stopped' = FALSE
    /\ UNCHANGED <<sessionItem, roomItem, isHost, autoEntered, driven, watching,
                   attached, joinNotice, stopLandedWatch, hostClosedGhost, roomStopMissedWatchTogether, backDisrupted>>

\* The history after PlayerProvider.play(it) takes a path other than the stage (StageOpen): `page` set, or no stage of `it`.
\*  - Already on the player page of `it`: no change.
\*  - A stream of another title in the corner (or docked), not on /watch/*: that stream is swapped for `it` in place
\*    (no navigation; on the Watch Together page a swap to the room's title docks on its stage).
\*  - Else open(): on /watch/* the top entry is replaced, on any other page /watch/:id is pushed once.
PlayHist(it) ==
    LET target == WatchRoute(it)
    IN IF IsWatch(CurrentRoute) /\ CurrentRoute = target /\ sessionItem = it THEN history
       ELSE IF ~IsWatch(CurrentRoute) /\ sessionItem # "none" /\ sessionItem # it THEN history
       ELSE IF IsWatch(CurrentRoute) THEN [history EXCEPT ![Len(history)] = target]
       ELSE Append(history, target)

\* The model's history is bounded; a browser's is not. A push needs room, so a full history never loses an entry.
CanPlay(it) == Len(PlayHist(it)) <= MaxHist

\* User opens/plays an item (Play, Join, Open player, the corner's Open player, Launcher, or WatchTogetherBridge
\* auto-open): PlayerProvider.play without the stage path. On the Watch Together page, the room's title goes to StageOpen
\* unless the user asks for the player page ("Open player": play's `page` flag), so this action covers that case too.
\* Opening the room's title claims a room the page entered by itself (auto -> FALSE). Player.driven is
\* `!room || (room.item_id = id && (!auto || autoClaim))`: the model is always in a room, so an idle room drives nothing.
OpenPlayer(it) ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ it \in {"e1", "e2"}
    /\ CanPlay(it)
    /\ LET newAuto == IF autoEntered /\ roomItem = it THEN FALSE ELSE autoEntered
           newDriven == (roomItem # "none" /\ roomItem = it /\ ~newAuto)
           newWatching == newDriven
           newAttached == newWatching
           newNotice == (roomItem # "none" /\ (it # roomItem \/ newAuto))
       IN /\ history' = PlayHist(it)
          /\ sessionItem' = it
          /\ stopped' = FALSE
          /\ autoEntered' = newAuto
          /\ driven' = newDriven
          /\ watching' = newWatching
          /\ attached' = newAttached
          /\ joinNotice' = newNotice
          /\ UNCHANGED <<returnTo, roomItem, isHost, stopLandedWatch, hostClosedGhost, roomStopMissedWatchTogether, backDisrupted>>

\* play() of the room's title while the Watch Together page shows it on its stage (Watch here, Join, WatchTogetherBridge
\* auto-open, the room's next title), without `page`: the stream plays in the stage. The history does not change.
\* The claim (auto -> FALSE) and the room's driving are as in OpenPlayer.
StageOpen ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ CurrentRoute = "watch_together"
    /\ roomItem # "none"
    /\ LET it == roomItem
           newAuto == FALSE
           newDriven == TRUE
           newWatching == TRUE
       IN /\ sessionItem' = it
          /\ stopped' = FALSE
          /\ autoEntered' = newAuto
          /\ driven' = newDriven
          /\ watching' = newWatching
          /\ attached' = newWatching
          /\ joinNotice' = FALSE
          /\ UNCHANGED <<history, returnTo, roomItem, isHost, stopLandedWatch, hostClosedGhost, roomStopMissedWatchTogether, backDisrupted>>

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
                         stopLandedWatch, hostClosedGhost, roomStopMissedWatchTogether, backDisrupted>>

\* User stops/closes the player: the mini-player's Close; Back, or Escape -> Close, on the player page of any other
\* title or in a room the tab only auto-entered; Back or Escape on a player that failed (the room's title too).
\* Hardened rules:
\*  - If on /watch/* with the room's title: the Watch Together page. Back to it when the player was opened from it
\*    (returnTo = "watch_together"), else the /watch/* entry is replaced by "watch_together" (PlayerProvider exit()).
\*  - Else if on /watch/*: pops back; if previous entry were /watch/* or none, replaces to returnTo.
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
           toWatchTogether == onWatch /\ wasRoomItem /\ returnTo # "watch_together"
           newHist ==
               IF ~onWatch THEN history
               ELSE IF toWatchTogether THEN [history EXCEPT ![Len(history)] = "watch_together"]
               ELSE IF Len(history) > 1 /\ ~IsWatch(history[Len(history) - 1])
                    THEN SubSeq(history, 1, Len(history) - 1)
                    ELSE <<returnTo>>
           missedWatchTogether == onWatch /\ wasRoomItem /\ newHist[Len(newHist)] # "watch_together"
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
          /\ roomStopMissedWatchTogether' = (roomStopMissedWatchTogether \/ missedWatchTogether)
          /\ UNCHANGED <<returnTo, isHost, autoEntered, backDisrupted>>

\* Back or Escape on the player page of the room's title, in a room this tab takes part in (PlayerProvider
\* backToRoom: driven, not auto-entered), and the player did not fail: Player.back -> onBack -> exit(). The Watch Together page,
\* as for a stop (back to it, or the /watch/* entry replaced by it), but the stream goes on: the session stays, no
\* clear_item and no away, and the stage docks it (StageRoomItemDrivenAndWatching).
BackToRoom ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ IsWatch(CurrentRoute)
    /\ roomItem # "none" /\ sessionItem = roomItem
    /\ driven /\ ~autoEntered
    /\ LET toWatchTogether == returnTo # "watch_together"
           newHist ==
               IF toWatchTogether THEN [history EXCEPT ![Len(history)] = "watch_together"]
               ELSE IF Len(history) > 1 /\ ~IsWatch(history[Len(history) - 1])
                    THEN SubSeq(history, 1, Len(history) - 1)
                    ELSE <<returnTo>>
       IN /\ history' = newHist
          /\ UNCHANGED <<returnTo, sessionItem, stopped, roomItem, isHost, autoEntered, driven, watching,
                         attached, joinNotice, stopLandedWatch, hostClosedGhost, roomStopMissedWatchTogether>>
          \* The outcome the person sees: the Watch Together page, the room's title still set, this tab still on it.
          /\ backDisrupted' = (backDisrupted \/ newHist[Len(newHist)] # "watch_together" \/ roomItem' # roomItem
                                \/ sessionItem' # roomItem' \/ ~watching' \/ ~driven')

\* Browser page reload at CurrentRoute!
\* WatchTogetherRoot auto-enters with auto = TRUE.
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
           newDriven == newSession # "none" /\ roomItem # "none" /\ roomItem = newSession /\ ~newAuto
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
          /\ UNCHANGED <<history, returnTo, roomItem, isHost, stopLandedWatch, hostClosedGhost, roomStopMissedWatchTogether, backDisrupted>>

\* Host picks a new title (set_item: Play now in the room's prompt, the queue, the player's next episode; an idle room's
\* Play) -> the room switches to `it`, changed_by = this member. WatchTogetherBridge then opens `it` by itself with
\* PlayerProvider.play (no `page`), unless this tab already shows `it` (`alreadyOpen`: it opens nothing).
\*  - `docks`: on the Watch Together page with its stage (the wide window's desk), whose slot now holds `it`: the stage path,
\*    no history change. Without a stage (the phone's page) play takes the other paths (PlayHist).
\*  - `alreadyOpen`: no play, but a claim (`turn.claims`: this device's own Play, `ownPlay`, set the room to the title
\*    this tab shows), so the open player is driven, sends `here`, and its Close sends `clear_item`. Every path here
\*    therefore ends with the room claimed.
HostSetItem(it, docks) ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ isHost
    /\ it \in {"e1", "e2"}
    /\ it # roomItem
    /\ docks => (CurrentRoute = "watch_together" /\ sessionItem # it)
    /\ LET alreadyOpen == sessionItem = it
           newHist == IF alreadyOpen \/ docks THEN history ELSE PlayHist(it)
           newAuto == FALSE
           newDriven == ~newAuto
       IN /\ Len(newHist) <= MaxHist
          /\ roomItem' = it
          /\ history' = newHist
          /\ sessionItem' = it
          /\ stopped' = FALSE
          /\ autoEntered' = newAuto
          /\ driven' = newDriven
          /\ watching' = newDriven
          /\ attached' = newDriven
          /\ joinNotice' = FALSE
          /\ UNCHANGED <<returnTo, isHost, stopLandedWatch, hostClosedGhost, roomStopMissedWatchTogether, backDisrupted>>

\* Switch role between host and guest (models both host and guest sessions).
SwitchRole ==
    /\ steps = 0
    /\ isHost' = ~isHost
    /\ steps' = steps + 1
    /\ UNCHANGED <<history, returnTo, sessionItem, stopped, roomItem,
                   autoEntered, driven, watching, attached, joinNotice,
                   stopLandedWatch, hostClosedGhost, roomStopMissedWatchTogether, backDisrupted>>

Done ==
    /\ steps = MaxSteps
    /\ UNCHANGED vars

Next ==
    \/ NavigateBrowse("home") \/ NavigateBrowse("title") \/ NavigateBrowse("watch_together")
    \/ OpenPlayer("e1") \/ OpenPlayer("e2")
    \/ StageOpen
    \/ MinimizePlayer
    \/ StopPlayer
    \/ BackToRoom
    \/ ReloadPage
    \/ \E it \in {"e1", "e2"}, docks \in BOOLEAN : HostSetItem(it, docks)
    \/ SwitchRole
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Invariants ----

TypeOK ==
    /\ Len(history) \in 1..MaxHist
    /\ returnTo \in {"home", "title", "watch_together"}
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

\* 2b. The room's title on the Watch Together page's stage is driven and watching, with no Join notice over it.
StageRoomItemDrivenAndWatching ==
    (CurrentRoute = "watch_together" /\ roomItem # "none" /\ sessionItem = roomItem /\ driven)
        => (watching /\ ~autoEntered /\ ~joinNotice)

\* 3. Stopping the player ALWAYS leaves /watch/* in one step (never lands on another player).
StopLeavesWatchInOneStep ==
    ~stopLandedWatch

\* 3b. Closing the room's title on its player page always lands on the Watch Together page.
StopRoomItemLandsOnWatchTogether ==
    ~roomStopMissedWatchTogether

\* 3c. Back from the room's title on its player page lands on the Watch Together page with the stream still playing there:
\*     the room keeps its title and this tab keeps watching it.
BackToRoomKeepsStream ==
    ~backDisrupted

\* 4. When the host stops the player of the room's title, the room clears its title (no ghost room).
HostStopClearsRoom ==
    ~hostClosedGhost

=============================================================================
