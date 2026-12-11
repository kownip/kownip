---
name: verify-lounge
description: "Formally verify kownip Lounge room state logic (multi-user membership, host inheritance, disconnect/return, queuing/up_next/passes, settings changes, concurrent seek/play/pause races, gate/CatchUp transitions, and playback-rate nudging) with TLA+ and /statechart. Use before finishing any change to crates/playback/src/lounge/ or kow/apps/app/src/lounge/."
---

# Verify Lounge Room State Logic

This skill verifies the concurrent and state-machine invariants of kownip Lounge rooms across the Rust room state machine (`moss`) and the TypeScript playback driver/controller (`kow`) using bounded TLA+ models checked by TLC.

**Sync commit:** `ef302aec`

## When this skill applies

Run `git diff --name-only ef302aec..HEAD` (and `git status --short` for uncommitted edits). If any file in the **Coverage record** below changed, follow this skill before calling the change done.

## Coverage record

| Model (`docs/tla/`) | Covered codebase files & symbols | What it verifies |
| --- | --- | --- |
| [LoungeMembership.tla](../../../../docs/tla/LoungeMembership.tla) ([.cfg](../../../../docs/tla/LoungeMembership.cfg)) | `crates/playback/src/lounge/room.rs`: `Room::restore`, `Room::join`, `Room::disconnect`, `Room::user_leaves`, `Room::earliest_owner`, `Room::update_acting`, `Room::transfer`, `Room::clear_stale_host_prompts`, `Room::set_settings`, `Room::end_item`, `Room::next_candidate`, `Room::next_decision`, `Room::item_decision`, `Room::set_item`, `Room::switch_item`, `Room::tick`<br>`crates/playback/src/lounge/actor.rs`: `Actor::connect`, `Actor::next_candidate`, `Actor::set_item` | Multi-user joins & multi-device host presence, `acting_host` handoff after `HANDOFF_DELAY`, host transfer & `Leave` inheritance, `Room::restore` placeholders, room passes & `up_next` / `pending_item` title switching, mid-show `auto_next` toggles. |
| [LoungeSyncGate.tla](../../../../docs/tla/LoungeSyncGate.tla) ([.cfg](../../../../docs/tla/LoungeSyncGate.cfg)) | `crates/playback/src/lounge/room.rs`: `Room::play`, `Room::pause`, `Room::seek`, `Room::ready`, `Room::debounced`, `Room::controlled`, `Room::has_playable_watcher`, `Room::start_or_hold`, `Room::gate_members`, `Room::gate_satisfied`, `Room::demote_laggards`, `Room::tick_gate`, `Room::tick_stalls`, `Room::wait_for`, `Room::resume_now`, `Room::in_sync`, `Room::here`, `Room::away`, `Room::cant_play`, `Room::set_settings`, `Room::apply_item`, `Room::switch_item`<br>`kow/apps/app/src/lounge/driver.ts`: `Driver.handle`, `Driver.userPlay`, `Driver.userPause`, `Driver.userSeek` | Concurrent `Seek`/`Play`/`Pause` with `SEEK_DEBOUNCE` and `TOGGLE_DEBOUNCE`, stale `Ready(rev)` race, `Control::Host` changed mid-flight, `driver.ts` `holdUntil` protection against concurrent `State`, `Gate` transitions (`Normal`/`Joining`/`CatchUp`), `WaitFor`/`ResumeNow`/`RejoinGate`/`StallPolicy`, `CatchUp` + watching `Joining` promotion into `WaitingOn` on next episode (`apply_item`/`switch_item`), `here` during `Waiting` entering `Gate::Normal`, zero-watcher `Play` guard. |
| [LoungeRateNudge.tla](../../../../docs/tla/LoungeRateNudge.tla) ([.cfg](../../../../docs/tla/LoungeRateNudge.cfg)) | `kow/apps/app/src/lounge/controller.ts`: `step`, `nudge`, `expectedPosition`, `landingLead`, `BUFFERED_LEAD`<br>`kow/apps/app/src/lounge/driver.ts`: `Driver.resetController`, `Driver.runStep`, `Driver.readStart`, `Driver.checkRateJump`, `Driver.isSolo`, `Driver.report`, `Driver.userPlay`, `Driver.handleEvent` (`loadstart`/`emptied`/`waiting`)<br>`crates/playback/src/lounge/room.rs`: `Room::in_sync`, `Room::report`, `Room::lead_ms` | Playback-rate speed-up/slow-down (`±5%`, smoothed drift rate, steady rate hold, `RATE_START`, `RATE_STOP`, zero-crossing stop, `NUDGE_CONFIRM`, `NUDGE_REST`, `prefs.nudge` toggle, `checkRateJump` disabling `rateOk` on AVPlayer clock jumps), solo-watcher zero-drift re-anchoring (no rate nudge or drift prompt while solo), paused-player recovery in `normal`/`catch_up` gate (immediate `playAt` with rate reset within `READY_TOL`, buffered landing lead), single re-land only for `> NUDGE_LIMIT` (`500 ms`), `DriftPrompt` closing when leaving `Gate::Normal` or becoming solo, `inSyncSent` reset across room key changes. |
| [LoungePlayerSession.tla](../../../../docs/tla/LoungePlayerSession.tla) ([.cfg](../../../../docs/tla/LoungePlayerSession.cfg)) | `kow/apps/app/src/player/PlayerHost.tsx`: `PlayerProvider`, `Player` (`autoClaim`, `driven`, `open`, `play`, `stop`, `leave`, `stopped`)<br>`kow/apps/app/src/lounge/session.tsx`: `LoungeRoot` (`auto`, `claim`)<br>`kow/apps/app/src/lounge/LoungeBridge.tsx`: `LoungeBridge` (`alreadyOpen`, `notice`)<br>`kow/apps/app/src/lounge/presence.ts`: `useRoomPresence` (`here`, `away`, `clear_item`)<br>`kow/apps/app/src/App.tsx`: global nav shortcut guards while `.pl[data-mode="full"]` | Single player per browser tab (at most one `/watch/*` entry on the active history stack), page reload on `/watch/:id` auto-claiming the room (never stuck `Idle` with a Join banner over your own active player), one-step exit from `/watch/*` on Escape/Stop, and host closing the room's player always clearing the room title (`clear_item`). |
| [LoungePauseResume.tla](../../../../docs/tla/LoungePauseResume.tla) ([.cfg](../../../../docs/tla/LoungePauseResume.cfg)) | `kow/apps/app/src/lounge/controller.ts`: `step` (the `key` change that sets `pausedAt`, `holdAtRoomPosition`, the `serverNow < room.anchor` branch, `startLanding`, the `startResidualMs > NUDGE_LIMIT` re-land and `relanded`, the paused-player `playAt` in the `normal` gate, the steady `abs < HARD_SEEK` branch), `PAUSE_SETTLE`, `SETTLE`, `NUDGE_LIMIT`, `HARD_SEEK`<br>`kow/apps/app/src/lounge/driver.ts`: `Driver.runStep`, `Driver.readStart` | A phone (with or without rate control) through repeated room pause, wait and play cycles: a seek never runs while the pause is fresh (`< PAUSE_SETTLE`), a steady playing device never seeks below `HARD_SEEK`, a play with no big start error and no drift spike costs at most one seek, and a device that paused and waited at the room position starts with no seek (the "mobile keeps jumping after pause, wait, play" report). Real-code check of the same promise: `multiDeviceSync.test.ts` (`mobile (...) stays put through repeated pause/wait/play cycles`). |

## How to run the check

Run one command from the repository root (~3s total):

```sh
bash .agents/skills/verify-lounge/scripts/check.sh
```

To inspect any model or counterexample visually and trace its shortest path in plain English, run the pstack `/statechart` skill on `docs/tla/LoungeMembership.tla`, `docs/tla/LoungeSyncGate.tla`, `docs/tla/LoungeRateNudge.tla`, `docs/tla/LoungePlayerSession.tla`, or `docs/tla/LoungePauseResume.tla` (using their matching `.cfg` files).

## Properties & bounds

**Bounds & assumptions:**
- `LoungeMembership`: 3 users (`u1` owns `ep1`/`ep2`, `u2` owns `ep1` only, `u3` owns neither), 4 devices (`u1a`, `u1b`, `u2a`, `u3a`), `MaxMembers = 3`, at most 1 `Room::restore`, depth `MaxSteps = 7`. Combines `Join` + `Here` into `JoinDevice` (separate `here`/`away`/reload presence is verified in `LoungePlayerSession`). Does not model `Kick`, `Invite`/`Uninvite`, `JoinRequest` TTL expiry, or `FileGone`.
- `LoungeSyncGate`: 2 watching/idle members (`u1` host, `u2` guest), positions `{0, 10, 20}`, `MaxRev = 7`, depth `MaxSteps = 5`, at most 1 in-flight command and 1 in-flight `Ready` per client. Models discrete debounce/timeout transitions rather than continuous wall-clock timestamps.
- `LoungeRateNudge`: 1 client (toggling between solo and multi-user rooms), discrete drift buckets `{-250, -60, -15, -5, 0, 5, 15, 60, 250}` (in 10 ms units), depth `MaxSteps = 7`, up to 2 room-key epochs. Abstracts continuous frame timing (`requestVideoFrameCallback`, `playDelay` learning) into discrete step effects.
- `LoungePauseResume`: 1 device (rate control on or off), offset classes `zero`/`small`/`mid`/`big` (`SETTLE`, `NUDGE_LIMIT`, `HARD_SEEK`), up to 3 pause/play cycles, depth `MaxSteps = 14`. Time is abstract (pause `fresh` or `settled`, anchor passed or not). A start residual is one of `zero`/`small`/`mid`. Does not model the rate nudge's timing, `DriftPrompt` answers, gates other than `normal`, or `playDelay` learning.
- `LoungePlayerSession`: 1 browser tab, items `{"none", "e1", "e2"}`, routes `{"home", "title", "watch_e1", "watch_e2"}`, history stack bound `MaxHist = 4`, depth `MaxSteps = 7`, host or guest role. Abstracts browser `popstate` timing and React StrictMode double-effects.

**Verified invariants (all passing):**
- `LoungeMembership`: `TypeOK`, `HostIsValidMember`, `ActingClearedWhenHostPresent`, `HostAlwaysHasTrueAccess`, `EveryMemberAuthorized`, `AutoNextOffNoSwitch`, `AtMostOneItemPrompt`, `NoStalePendingAfterSwitch`.
- `LoungeSyncGate`: `TypeOK`, `WaitingOnValid`, `NoStaleReadyAccepted`, `NonHostNeverControlsUnderHostOnly`, `NoPlayingWithoutWatchers`, `NewItemResetsCatchUp`, `ClientHoldNotClobbered`, `SameUserFreshToggleNotDebounced`.
- `LoungeRateNudge`: `TypeOK`, `NoDoubleReland`, `RateNormalDuringLanding`, `PromptOnlyInNormalPlaying`, `InSyncResetsOnRoomChange`, `SoloNeverNudgesOrPrompts`, `NoRateFlipWithoutNormal`, `PausedPlayerRecoversOnStep`, `NoSmallStartReland`.
- `LoungePauseResume`: `TypeOK`, `NoSeekWhilePauseFresh`, `NoSteadySeek`, `CleanPlayAtMostOneSeek`, `PausedAndWaitedStartsWithoutSeek`.
- `LoungePlayerSession`: `TypeOK`, `AtMostOneWatchOnHistory`, `WatchRoomItemAlwaysDrivenAndWatching`, `StopLeavesWatchInOneStep`, `HostStopClearsRoom`.

## Workflow when code changes

1. **Check diff against the coverage record:** Inspect `git diff` across `crates/playback/src/lounge/` and `kow/apps/app/src/lounge/`.
2. **Update the TLA+ model first if behavior changed:** Every action and guard in `docs/tla/Lounge*.tla` must match the edited Rust/TS functions one-to-one. Never weaken an invariant to force a pass.
3. **Run the check and read with `/statechart`:** Run `bash .agents/skills/verify-lounge/scripts/check.sh`. When an invariant fails, inspect the shortest path with `/statechart` to distinguish a **real bug** (the model accurately reflects the code and the invariant legitimately forbids the reachable bad state) from a **modeling error** (an action guard or state update in `.tla` diverges from the actual code).
4. **Fix regressions before finishing:** Do not leave a failing invariant unexplained.
5. **Advance the sync commit:** Only after confirming all TLA+ models accurately describe the code at the new commit and `check.sh` exits 0, update the sync commit SHA in this file.
