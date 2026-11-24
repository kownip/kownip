// Pure sync logic: room snapshot and local player in, effects out.
import type { GateState, Room } from './protocol'

export const HARD_SEEK = 2000
export const DRIFT_CONFIRM = 3000
export const DRIFT_PROMPT = 5000
export const STAY_STEP = 5000
export const LAND_BUFFER = 5000
export const MIN_LEAD = 3000
export const MAX_LEAD = 30_000
export const READY_TOL = 500
export const SETTLE = 40
export const SYNC_CONFIRM = 2000
export const START_TOL = 100
export const RELAND_CONFIRM = 1000 // an offset after our own landing must last this long before it is corrected
export const END_MARGIN = 250 // a landing stays this far before the end of the media
export const PLAY_GRACE = 2000 // a landing that has not started playing this long after its target instant has failed

export interface LocalPlayer {
  positionMs: number
  paused: boolean
  canPlay: boolean // readyState >= HAVE_FUTURE_DATA
  bufferedAheadMs: number
  seeking: boolean
}

export interface Input {
  room: Room
  gate: GateState
  serverNow: number
  local: LocalPlayer
  seekEstimateMs: number
  extraLeadMs: number // minimum time of the loading animation
  durationMs?: number
  answer?: 'sync' | 'stay'
  startResidualMs?: number // set once per start: expected room position minus local, after a playAt start
  startTolMs?: number // the residual that is too large to keep; START_TOL when unset
}

export type Effect =
  | { kind: 'pause' }
  | { kind: 'seek'; toMs: number }
  | { kind: 'playAt'; serverMs: number; positionMs: number } // positionMs: room position at serverMs
  | { kind: 'send'; msg: SendMsg }
  | { kind: 'prompt'; driftMs: number }
  | { kind: 'closePrompt' }

type SendMsg =
  | { t: 'ready'; rev: number; position_ms: number }
  | { t: 'in_sync'; position_ms: number; at: number }

interface Landing {
  targetMs: number
  leadMs: number
  played: boolean
}

export interface State {
  key: string | null // phase, position and anchor of the room
  readyRev: number | null
  playAtRev: number | null
  landing: Landing | null
  driftSince: number | null
  prompt: { at: number; driftMs: number } | null
  stayBase: number | null
  syncSince: number | null
  inSyncSent: boolean
  relanded: boolean // this landing already re-landed after a late start
}

export const initialState: State = {
  key: null,
  readyRev: null,
  playAtRev: null,
  landing: null,
  driftSince: null,
  prompt: null,
  stayBase: null,
  syncSince: null,
  inSyncSent: false,
  relanded: false,
}

export function expectedPosition(room: Room, serverNow: number, durationMs?: number): number {
  if (room.phase !== 'playing' || serverNow < room.anchor) return room.position_ms
  const p = room.position_ms + Math.max(0, serverNow - room.anchor)
  return durationMs === undefined ? p : Math.min(p, durationMs)
}

export function landingLead(seekEstimateMs: number, extraLeadMs: number, factor = 1): number {
  const base = Math.max(MIN_LEAD, 1.5 * seekEstimateMs) + extraLeadMs
  return Math.min(MAX_LEAD, Math.max(MIN_LEAD, base * factor))
}

export function step(
  prev: State,
  input: Input,
  now: number,
): { state: State; effects: Effect[] } {
  const { room, local, serverNow } = input
  const effects: Effect[] = []
  let s: State = { ...prev }

  const key = `${room.phase}|${room.position_ms}|${room.anchor}`
  if (key !== s.key) {
    s = { ...s, key, landing: null, driftSince: null, stayBase: null, syncSince: null, relanded: false }
    if (s.prompt) effects.push({ kind: 'closePrompt' })
    s.prompt = null
  }
  if (input.gate !== 'joining') s.inSyncSent = false

  // `pausing`: a pause effect of this step is not in the snapshot yet.
  const settled = (pausing = false): boolean =>
    (local.paused || pausing) &&
    !local.seeking &&
    local.canPlay &&
    Math.abs(local.positionMs - room.position_ms) <= SETTLE

  // Pause and move to the room position.
  const holdAtRoomPosition = (): void => {
    if (!local.paused) effects.push({ kind: 'pause' })
    if (!local.seeking && Math.abs(local.positionMs - room.position_ms) > SETTLE) {
      effects.push({ kind: 'seek', toMs: room.position_ms })
    }
  }

  if (room.phase !== 'playing') {
    s.landing = null
    s.driftSince = null
    s.syncSince = null
    holdAtRoomPosition()
    if (room.phase !== 'ended' && room.phase !== 'idle' && settled() && s.readyRev !== room.rev) {
      effects.push({ kind: 'send', msg: { t: 'ready', rev: room.rev, position_ms: room.position_ms } })
      s.readyRev = room.rev
    }
    return { state: s, effects }
  }

  if (serverNow < room.anchor) {
    if (s.playAtRev === room.rev) return { state: s, effects }
    // A host that pressed Play is already playing: the pause below must not cost the start. The snapshot
    // still says "playing", and the next step comes after the anchor, so the start would be skipped.
    const pausing = !local.paused
    holdAtRoomPosition()
    if (settled(pausing)) {
      effects.push({ kind: 'playAt', serverMs: room.anchor, positionMs: room.position_ms })
      s.playAtRev = room.rev
    }
    return { state: s, effects }
  }

  const expected = expectedPosition(room, serverNow, input.durationMs)

  // A target past the end of the media can never be reached: keep it inside.
  const clampTarget = (ms: number): number =>
    input.durationMs === undefined ? ms : Math.max(Math.min(expected, input.durationMs), Math.min(ms, input.durationMs - END_MARGIN))

  const startLanding = (factor: number, relanding = false): void => {
    const leadMs = landingLead(input.seekEstimateMs, input.extraLeadMs, factor)
    const targetMs = clampTarget(expected + leadMs)
    effects.push({ kind: 'pause' }, { kind: 'seek', toMs: targetMs })
    s.landing = { targetMs, leadMs, played: false }
    s.driftSince = null
    s.syncSince = null
    s.relanded = relanding
  }

  if (s.landing) {
    const l = s.landing
    if (l.played) {
      if (!local.paused) {
        s.landing = null
      } else if (expected >= l.targetMs + PLAY_GRACE) {
        // play() never took effect (refused, or stuck on a stalled native player): the room is far ahead of
        // the target, so land again with a longer lead. Without this the landing waited for ever.
        const next = Math.min(MAX_LEAD, l.leadMs * 2)
        const targetMs = clampTarget(expected + next)
        effects.push({ kind: 'pause' }, { kind: 'seek', toMs: targetMs })
        s.landing = { targetMs, leadMs: next, played: false }
        return { state: s, effects }
      } else {
        return { state: s, effects }
      }
    } else {
      if (expected >= l.targetMs) {
        const next = Math.min(MAX_LEAD, l.leadMs * 2)
        const targetMs = clampTarget(expected + next)
        effects.push({ kind: 'pause' }, { kind: 'seek', toMs: targetMs })
        s.landing = { targetMs, leadMs: next, played: false }
      } else if (
        // Near the end there is less than LAND_BUFFER left to buffer: all of it is enough.
        local.bufferedAheadMs >= (input.durationMs === undefined ? LAND_BUFFER : Math.min(LAND_BUFFER, Math.max(0, input.durationMs - l.targetMs - END_MARGIN))) &&
        local.canPlay &&
        !local.seeking &&
        Math.abs(local.positionMs - l.targetMs) <= READY_TOL
      ) {
        effects.push({ kind: 'playAt', serverMs: serverNow + (l.targetMs - expected), positionMs: l.targetMs })
        s.landing = { ...l, played: true }
      }
      return { state: s, effects }
    }
  }

  // A start that came late or early: land once more, alone, with the delay the driver has now learned.
  if (input.startResidualMs !== undefined && !s.relanded && Math.abs(input.startResidualMs) > (input.startTolMs ?? START_TOL)) {
    startLanding(1, true)
    return { state: s, effects }
  }

  const drift = expected - local.positionMs
  const abs = Math.abs(drift)

  if (input.gate === 'joining') {
    if (local.paused || abs > READY_TOL) {
      startLanding(1)
      return { state: s, effects }
    }
    if (s.syncSince === null) s.syncSince = now
    if (!s.inSyncSent && now - s.syncSince >= SYNC_CONFIRM) {
      effects.push({ kind: 'send', msg: { t: 'in_sync', position_ms: local.positionMs, at: serverNow } })
      s.inSyncSent = true
    }
    return { state: s, effects }
  }

  if (input.gate === 'catch_up') {
    if (abs >= HARD_SEEK) startLanding(1)
    return { state: s, effects }
  }

  // Normal gate, already playing.
  if (s.prompt) {
    const p = s.prompt
    if (abs < HARD_SEEK) {
      // The players came back together while the question was open (a seek that loaded slowly): the question is
      // stale, and "Sync" would pause a guest that is in sync for a landing it does not need.
      effects.push({ kind: 'closePrompt' })
      s.prompt = null
      s.driftSince = null
      s.stayBase = null
    } else if (input.answer === 'sync' || now - p.at >= DRIFT_PROMPT) {
      effects.push({ kind: 'closePrompt' })
      s.prompt = null
      startLanding(1)
    } else if (input.answer === 'stay') {
      effects.push({ kind: 'closePrompt' })
      s.stayBase = p.driftMs
      s.prompt = null
      s.driftSince = null
    }
    return { state: s, effects }
  }

  if (abs < HARD_SEEK) {
    s.driftSince = null
    s.stayBase = null
    return { state: s, effects }
  }
  // The guest did not choose this offset: its own landing missed. Land again soon, without the prompt
  // (relanded stays set, so the start check does not re-land a third time). The short confirm skips a
  // position that is wrong for a moment right after the play.
  if (s.relanded && s.stayBase === null) {
    s.driftSince ??= now
    if (now - s.driftSince >= RELAND_CONFIRM) startLanding(1, true)
    return { state: s, effects }
  }
  const threshold = s.stayBase === null ? HARD_SEEK : s.stayBase + STAY_STEP
  if (abs < threshold) {
    s.driftSince = null
    return { state: s, effects }
  }
  if (s.driftSince === null) s.driftSince = now
  if (now - s.driftSince >= DRIFT_CONFIRM) {
    effects.push({ kind: 'prompt', driftMs: drift })
    s.prompt = { at: now, driftMs: abs }
  }
  return { state: s, effects }
}
