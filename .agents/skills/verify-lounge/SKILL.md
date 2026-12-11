---
name: verify-lounge
description: "Formally verify kownip Lounge room state logic (multi-user membership, host inheritance, disconnect/return, queuing/up_next/passes, settings changes, concurrent seek/play/pause races, gate/CatchUp transitions, and playback-rate nudging) with TLA+ and /statechart. Use before finishing any change to crates/playback/src/lounge/ or kow/apps/app/src/lounge/."
---

# Verify Lounge Room State Logic

This skill verifies the concurrent and state-machine invariants of kownip Lounge rooms across the Rust room state machine (`moss`) and the TypeScript playback driver/controller (`kow`) using bounded TLA+ models checked by TLC.

**Sync commit:** `80297474`

## When this skill applies

Run `git diff --name-only 80297474..HEAD` (and `git status --short` for uncommitted edits). If any file in the **Coverage record** below changed, follow this skill before calling the change done.

## Coverage record

| Model (`docs/tla/`) | Covered codebase files & symbols | What it verifies |
| --- | --- | --- |
| [LoungeMembership.tla](../../../../docs/tla/LoungeMembership.tla) ([.cfg](../../../../docs/tla/LoungeMembership.cfg)) | `crates/playback/src/lounge/room.rs`: `Room::restore`, `Room::join`, `Room::disconnect`, `Room::user_leaves`, `Room::earliest_owner`, `Room::update_acting`, `Room::transfer`, `Room::clear_stale_host_prompts`, `Room::set_settings`, `Room::end_item`, `Room::next_candidate`, `Room::next_decision`, `Room::item_decision`, `Room::set_item`, `Room::switch_item`, `Room::tick`<br>`crates/playback/src/lounge/actor.rs`: `Actor::connect`, `Actor::next_candidate`, `Actor::set_item` | Multi-user joins & multi-device host presence, `acting_host` handoff after `HANDOFF_DELAY`, host transfer & `Leave` inheritance, `Room::restore` placeholders, room passes & `up_next` / `pending_item` title switching, mid-show `auto_next` toggles. |
| [LoungeSyncGate.tla](../../../../docs/tla/LoungeSyncGate.tla) ([.cfg](../../../../docs/tla/LoungeSyncGate.cfg)) | `crates/playback/src/lounge/room.rs`: `Room::play`, `Room::pause`, `Room::seek`, `Room::ready`, `Room::debounced`, `Room::controlled`, `Room::has_playable_watcher`, `Room::start_or_hold`, `Room::gate_members`, `Room::gate_satisfied`, `Room::demote_laggards`, `Room::tick_gate`, `Room::tick_stalls`, `Room::wait_for`, `Room::resume_now`, `Room::in_sync`, `Room::here`, `Room::away`, `Room::cant_play`, `Room::set_settings`, `Room::apply_item`, `Room::switch_item`<br>`kow/apps/app/src/lounge/driver.ts`: `Driver.handle`, `Driver.userPlay`, `Driver.userPause`, `Driver.userSeek` | Concurrent `Seek`/`Play`/`Pause` with `SEEK_DEBOUNCE` and `TOGGLE_DEBOUNCE`, stale `Ready(rev)` race, `Control::Host` changed mid-flight, `driver.ts` `holdUntil` protection against concurrent `State`, `Gate` transitions (`Normal`/`Joining`/`CatchUp`), `WaitFor`/`ResumeNow`/`RejoinGate`/`StallPolicy`, `CatchUp` reset on new title, zero-watcher `Play` guard. |
| [LoungeRateNudge.tla](../../../../docs/tla/LoungeRateNudge.tla) ([.cfg](../../../../docs/tla/LoungeRateNudge.cfg)) | `kow/apps/app/src/lounge/controller.ts`: `step`, `nudge`, `expectedPosition`, `landingLead`<br>`kow/apps/app/src/lounge/driver.ts`: `Driver.resetController`, `Driver.runStep`, `Driver.readStart`, `Driver.handleEvent` (`loadstart`/`emptied`)<br>`crates/playback/src/lounge/room.rs`: `Room::in_sync` | Playback-rate speed-up/slow-down (`±5%`, `RATE_START`, `RATE_STOP`, `NUDGE_CONFIRM`, `NUDGE_REST`, `prefs.nudge` toggle), landing & single re-land from `startResidualMs`, `DriftPrompt` closing when leaving `Gate::Normal`, `inSyncSent` reset across room key changes. |

## How to run the check

Run one command from the repository root (~3s total):

```sh
bash .agents/skills/verify-lounge/scripts/check.sh
```

To inspect any model or counterexample visually and trace its shortest path in plain English, run the pstack `/statechart` skill on `docs/tla/LoungeMembership.tla`, `docs/tla/LoungeSyncGate.tla`, or `docs/tla/LoungeRateNudge.tla` (using their matching `.cfg` files).

## Properties & bounds

**Bounds & assumptions:**
- `LoungeMembership`: 3 users (`u1` owns `ep1`/`ep2`, `u2` owns `ep1` only, `u3` owns neither), 4 devices (`u1a`, `u1b`, `u2a`, `u3a`), `MaxMembers = 3`, at most 1 `Room::restore`, depth `MaxSteps = 7`. Does not model `Kick`, `Invite`/`Uninvite`, `JoinRequest` TTL expiry, or `FileGone`.
- `LoungeSyncGate`: 2 watching/idle members (`u1` host, `u2` guest), positions `{0, 10, 20}`, `MaxRev = 7`, depth `MaxSteps = 5`, at most 1 in-flight command and 1 in-flight `Ready` per client. Models discrete debounce/timeout transitions rather than continuous wall-clock timestamps.
- `LoungeRateNudge`: 1 client, discrete drift buckets `{-250, -60, -15, -5, 0, 5, 15, 60, 250}` (in 10 ms units), depth `MaxSteps = 8`, up to 2 room-key epochs. Abstracts continuous frame timing (`requestVideoFrameCallback`, `playDelay` learning) into discrete step effects.

**Verified invariants (all passing):**
- `LoungeMembership`: `TypeOK`, `HostIsValidMember`, `ActingClearedWhenHostPresent`, `HostAlwaysHasTrueAccess`, `EveryMemberAuthorized`, `AutoNextOffNoSwitch`, `AtMostOneItemPrompt`, `NoStalePendingAfterSwitch`.
- `LoungeSyncGate`: `TypeOK`, `WaitingOnValid`, `NoStaleReadyAccepted`, `NonHostNeverControlsUnderHostOnly`, `NoPlayingWithoutWatchers`, `NewItemResetsCatchUp`, `ClientHoldNotClobbered`, `SameUserFreshToggleNotDebounced`.
- `LoungeRateNudge`: `TypeOK`, `NoDoubleReland`, `RateNormalDuringLanding`, `PromptOnlyInNormalPlaying`, `InSyncResetsOnRoomChange`.

## Workflow when code changes

1. **Check diff against the coverage record:** Inspect `git diff` across `crates/playback/src/lounge/` and `kow/apps/app/src/lounge/`.
2. **Update the TLA+ model first if behavior changed:** Every action and guard in `docs/tla/Lounge*.tla` must match the edited Rust/TS functions one-to-one. Never weaken an invariant to force a pass.
3. **Run the check and read with `/statechart`:** Run `bash .agents/skills/verify-lounge/scripts/check.sh`. When an invariant fails, inspect the shortest path with `/statechart` to distinguish a **real bug** (the model accurately reflects the code and the invariant legitimately forbids the reachable bad state) from a **modeling error** (an action guard or state update in `.tla` diverges from the actual code).
4. **Fix regressions before finishing:** Do not leave a failing invariant unexplained.
5. **Advance the sync commit:** Only after confirming all three TLA+ models accurately describe the code at the new commit and `check.sh` exits 0, update the sync commit SHA in this file.
