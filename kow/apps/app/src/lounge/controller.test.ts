import { describe, expect, it } from 'vitest'
import {
  DRIFT_CONFIRM, DRIFT_PROMPT, HARD_SEEK, MAX_LEAD, MAX_NUDGE, MIN_LEAD, NUDGE_CONFIRM, NUDGE_LIMIT, NUDGE_REST, PAUSE_SETTLE, PLAY_GRACE, RATE_START, RATE_STOP, RATE_WINDOW, RELAND_CONFIRM, START_TOL,
  expectedPosition, initialState, landingLead, step,
  type Effect, type Input, type State,
} from './controller'
import type { Room } from './protocol'

const room = (o: Partial<Room> = {}): Room => ({
  rev: 1, name: 'r', item_id: 1, file_id: 1, phase: 'playing', position_ms: 10_000, anchor: 1000,
  settings: {} as Room['settings'], host: 1, waiting_on: [], ...o,
})

type Over = Partial<Omit<Input, 'local'>> & { local?: Partial<Input['local']> }

const LEAD = 3000 // landingLead(2200, 0): the default seek estimate below
// Playing room: expected position is 10000 + (serverNow - 1000).
const input = (o: Over = {}): Input => {
  const { local, ...rest } = o
  return {
    room: room(), gate: 'normal', serverNow: 21_000,
    local: { positionMs: 30_000, paused: false, canPlay: true, bufferedAheadMs: 10_000, seeking: false, ...local },
    seekEstimateMs: 2200, extraLeadMs: 0, ...rest, // a lead of 3000
  }
}
// Local position that gives the wanted drift at serverNow 21000 (expected 30000).
const withDrift = (d: number) => ({ positionMs: 30_000 - d })

class Run {
  state: State = initialState
  step(i: Input, now: number): Effect[] {
    const r = step(this.state, i, now)
    this.state = r.state
    return r.effects
  }
}
const kinds = (e: Effect[]) => e.map((x) => x.kind)

describe('expectedPosition', () => {
  it('advances while playing', () => {
    expect(expectedPosition(room(), 6000)).toBe(15_000)
  })
  it('holds before the anchor and when not playing', () => {
    expect(expectedPosition(room(), 500)).toBe(10_000)
    expect(expectedPosition(room({ phase: 'paused' }), 9000)).toBe(10_000)
  })
  it('clamps to the duration only when known', () => {
    expect(expectedPosition(room(), 100_000, 20_000)).toBe(20_000)
    expect(expectedPosition(room(), 100_000)).toBe(109_000)
  })
})

describe('paused, waiting, ended', () => {
  const paused = (o: Partial<Room> = {}) => room({ phase: 'paused', ...o })
  it('pauses and seeks when off position', () => {
    const r = new Run()
    const e = r.step(input({ room: paused(), local: { positionMs: 12_000 } }), 0)
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 10_000 }])
  })
  it('seeks only beyond SETTLE', () => {
    const r = new Run()
    expect(kinds(r.step(input({ room: paused(), local: { positionMs: 10_040, paused: true } }), 0))).toEqual(['send'])
    expect(kinds(new Run().step(input({ room: paused(), local: { positionMs: 10_041, paused: true } }), 0))).toEqual(['seek'])
  })
  it('a pause from play: pauses at once, seeks to the room position after PAUSE_SETTLE', () => {
    const r = new Run()
    r.step(input({ local: withDrift(0) }), 100) // playing, in sync
    const atPause = input({ room: paused({ rev: 2, position_ms: 31_000 }), local: { positionMs: 30_200 } })
    expect(r.step(atPause, 200)).toEqual([{ kind: 'pause' }, { kind: 'wake', afterMs: PAUSE_SETTLE }])
    const still = input({ room: paused({ rev: 2, position_ms: 31_000 }), local: { positionMs: 30_200, paused: true } })
    expect(r.step(still, 200 + PAUSE_SETTLE - 1)).toEqual([{ kind: 'wake', afterMs: 1 }])
    expect(r.step(still, 200 + PAUSE_SETTLE)).toEqual([{ kind: 'seek', toMs: 31_000 }])
  })
  it('a pause from play with no error: no wake, ready as before', () => {
    const r = new Run()
    r.step(input({ local: withDrift(0) }), 100)
    expect(kinds(r.step(input({ room: paused({ rev: 2, position_ms: 30_000 }), local: { positionMs: 30_000, paused: true } }), 200))).toEqual(['send'])
  })
  it('the device that pressed Pause (already paused when the room says so) also waits PAUSE_SETTLE', () => {
    const r = new Run()
    r.step(input({ local: withDrift(0) }), 100)
    const own = input({ room: paused({ rev: 2, position_ms: 31_000 }), local: { positionMs: 30_200, paused: true } })
    expect(r.step(own, 200)).toEqual([{ kind: 'wake', afterMs: PAUSE_SETTLE }])
  })
  it('a seek in a paused room applies at once', () => {
    const r = new Run()
    r.step(input({ local: withDrift(0) }), 100)
    r.step(input({ room: paused({ rev: 2, position_ms: 30_000 }), local: { positionMs: 30_000, paused: true } }), 200)
    expect(r.step(input({ room: paused({ rev: 3, position_ms: 50_000 }), local: { positionMs: 30_000, paused: true } }), 250)).toEqual([{ kind: 'seek', toMs: 50_000 }])
  })
  it('does not seek again while seeking', () => {
    expect(new Run().step(input({ room: paused(), local: { positionMs: 1, paused: true, seeking: true } }), 0)).toEqual([])
  })
  it('sends ready once per rev when settled', () => {
    const r = new Run()
    const i = input({ room: paused({ rev: 4 }), local: { positionMs: 10_000, paused: true } })
    expect(r.step(i, 0)).toEqual([{ kind: 'send', msg: { t: 'ready', rev: 4, position_ms: 10_000 } }])
    expect(r.step(i, 500)).toEqual([])
    const j = input({ room: paused({ rev: 5 }), local: { positionMs: 10_000, paused: true } })
    expect(kinds(r.step(j, 1000))).toEqual(['send'])
  })
  it('waits for canPlay before ready', () => {
    const r = new Run()
    const loc = { positionMs: 10_000, paused: true, canPlay: false }
    expect(r.step(input({ room: paused(), local: loc }), 0)).toEqual([])
    expect(kinds(r.step(input({ room: paused(), local: { ...loc, canPlay: true } }), 1))).toEqual(['send'])
  })
  it('works for waiting and sends no ready when ended', () => {
    const loc = { positionMs: 10_000, paused: true }
    expect(kinds(new Run().step(input({ room: paused({ phase: 'waiting' }), local: loc }), 0))).toEqual(['send'])
    expect(new Run().step(input({ room: paused({ phase: 'ended' }), local: loc }), 0)).toEqual([])
  })
})

describe('scheduled start', () => {
  const sched = room({ anchor: 5000 })
  it('holds, then emits playAt once per rev', () => {
    const r = new Run()
    const off = input({ room: sched, serverNow: 4000, local: { positionMs: 0, paused: true } })
    expect(r.step(off, 0)).toEqual([{ kind: 'seek', toMs: 10_000 }])
    const ok = input({ room: sched, serverNow: 4100, local: { positionMs: 10_000, paused: true } })
    expect(r.step(ok, 100)).toEqual([{ kind: 'playAt', serverMs: 5000, positionMs: 10_000 }])
    expect(r.step(ok, 200)).toEqual([])
    // The driver may start early: no pause is emitted.
    expect(r.step(input({ room: sched, serverNow: 4900, local: { positionMs: 10_010, paused: false } }), 900)).toEqual([])
    expect(kinds(r.step(input({ room: { ...sched, rev: 2 }, serverNow: 4950, local: { positionMs: 10_000, paused: true } }), 950))).toEqual(['playAt'])
  })
  it('pauses a player that is already playing and still emits playAt in the same step', () => {
    // The host pressed Play: the element plays before the room's start instant arrives.
    const e = new Run().step(input({ room: sched, serverNow: 4990, local: { positionMs: 10_000, paused: false } }), 0)
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'playAt', serverMs: 5000, positionMs: 10_000 }])
  })
  it('does not emit playAt in that step when the playing player is far from the start position', () => {
    const e = new Run().step(input({ room: sched, serverNow: 4990, local: { positionMs: 20_000, paused: false } }), 0)
    expect(kinds(e)).toEqual(['pause', 'seek'])
  })
  it('does not emit playAt before canPlay', () => {
    const e = new Run().step(input({ room: sched, serverNow: 4000, local: { positionMs: 10_000, paused: true, canPlay: false } }), 0)
    expect(e).toEqual([])
  })
})

describe('drift prompt', () => {
  it('ignores drift below HARD_SEEK', () => {
    const r = new Run()
    for (let t = 0; t < 10_000; t += 500) expect(r.step(input({ local: withDrift(1999) }), t)).toEqual([])
  })
  it('prompts after DRIFT_CONFIRM at HARD_SEEK', () => {
    const r = new Run()
    expect(r.step(input({ local: withDrift(HARD_SEEK) }), 0)).toEqual([])
    expect(r.step(input({ local: withDrift(HARD_SEEK) }), DRIFT_CONFIRM - 1)).toEqual([])
    expect(r.step(input({ local: withDrift(HARD_SEEK) }), DRIFT_CONFIRM)).toEqual([{ kind: 'prompt', driftMs: 2000 }])
  })
  it('restarts the confirm timer when drift drops', () => {
    const r = new Run()
    r.step(input({ local: withDrift(2500) }), 0)
    r.step(input({ local: withDrift(1999) }), 2000)
    r.step(input({ local: withDrift(2500) }), 2500)
    expect(r.step(input({ local: withDrift(2500) }), 5499)).toEqual([])
    expect(kinds(r.step(input({ local: withDrift(2500) }), 5500))).toEqual(['prompt'])
  })
  it('reports negative drift when ahead', () => {
    const r = new Run()
    r.step(input({ local: withDrift(-2500) }), 0)
    expect(r.step(input({ local: withDrift(-2500) }), 3000)).toEqual([{ kind: 'prompt', driftMs: -2500 }])
  })
  const prompted = (): Run => {
    const r = new Run()
    r.step(input({ local: withDrift(2000) }), 0)
    r.step(input({ local: withDrift(2000) }), 3000)
    return r
  }
  it('lands on answer sync', () => {
    const r = prompted()
    const e = r.step(input({ local: withDrift(2000), answer: 'sync' }), 3100)
    expect(kinds(e)).toEqual(['closePrompt', 'pause', 'seek'])
  })
  it('lands when the prompt times out at DRIFT_PROMPT', () => {
    const r = prompted()
    expect(r.step(input({ local: withDrift(2000) }), 3000 + DRIFT_PROMPT - 1)).toEqual([])
    expect(kinds(r.step(input({ local: withDrift(2000) }), 3000 + DRIFT_PROMPT))).toEqual(['closePrompt', 'pause', 'seek'])
  })
  it('stay: asks again at +5 s, then +5 s more', () => {
    const r = prompted()
    expect(r.step(input({ local: withDrift(2000), answer: 'stay' }), 3100)).toEqual([{ kind: 'closePrompt' }])
    let t = 4000
    for (const d of [2000, 6999]) {
      r.step(input({ local: withDrift(d) }), t)
      expect(r.step(input({ local: withDrift(d) }), (t += 10_000))).toEqual([])
    }
    r.step(input({ local: withDrift(7000) }), (t += 1000))
    expect(r.step(input({ local: withDrift(7000) }), t + DRIFT_CONFIRM)).toEqual([{ kind: 'prompt', driftMs: 7000 }])
    t += DRIFT_CONFIRM
    expect(r.step(input({ local: withDrift(7000), answer: 'stay' }), t)).toEqual([{ kind: 'closePrompt' }])
    r.step(input({ local: withDrift(11_999) }), t + 1)
    expect(r.step(input({ local: withDrift(11_999) }), t + 10_000)).toEqual([])
    r.step(input({ local: withDrift(12_000) }), t + 11_000)
    expect(kinds(r.step(input({ local: withDrift(12_000) }), t + 11_000 + DRIFT_CONFIRM))).toEqual(['prompt'])
  })
  it('a new room position resets stay and closes the prompt', () => {
    const r = prompted()
    // Stay first, then a seek resets: threshold is HARD_SEEK again.
    r.step(input({ local: withDrift(2000), answer: 'stay' }), 3100)
    const seeked = room({ rev: 2, position_ms: 50_000 })
    // expected = 50000 + (21000-1000) = 70000; drift 2000.
    const i = (t: number, pos: number) => input({ room: seeked, local: { positionMs: pos }, serverNow: 21_000 + t })
    r.step(i(0, 68_000), 4000)
    expect(kinds(r.step(i(3000, 71_000), 7000))).toEqual(['prompt'])
  })
  it('a new rev with the same phase, position and anchor keeps the state', () => {
    const r = prompted()
    r.step(input({ local: withDrift(2000), answer: 'stay' }), 3100)
    r.step(input({ room: room({ rev: 2 }), local: withDrift(2000) }), 3200)
    expect(r.step(input({ room: room({ rev: 2 }), local: withDrift(2000) }), 9000)).toEqual([])
  })
  it('closes the prompt when the players are back together, and Sync then does nothing', () => {
    const r = prompted()
    // The guest was behind for a moment (a slow seek) and has caught up: the 2 s question is stale.
    expect(r.step(input({ local: withDrift(300) }), 3500)).toEqual([{ kind: 'closePrompt' }])
    expect(r.step(input({ local: withDrift(300), answer: 'sync' }), 3600)).toEqual([])
    // It never lands on its own after the timeout either.
    expect(r.step(input({ local: withDrift(300) }), 3000 + DRIFT_PROMPT + 1000)).toEqual([])
  })
  it('a Sync answered while in sync does not land', () => {
    const r = prompted()
    expect(kinds(r.step(input({ local: withDrift(0), answer: 'sync' }), 3100))).toEqual(['closePrompt'])
  })
  it('closes an open prompt when the room changes', () => {
    const r = prompted()
    const e = r.step(input({ room: room({ rev: 2, phase: 'paused' }), local: withDrift(2000) }), 3200)
    expect(e[0]).toEqual({ kind: 'closePrompt' })
  })
})

describe('landing near the end', () => {
  it('keeps the target inside the media and plays with less than LAND_BUFFER left to buffer', () => {
    const r = new Run()
    // expected 30000; duration 32000: a 3 s lead would be past the end.
    const i = (o: Over = {}) => input({ gate: 'catch_up', durationMs: 32_000, local: withDrift(HARD_SEEK), ...o })
    const e = r.step(i(), 0)
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 31_750 }])
    // Everything that can be buffered (1.5 s) is buffered: the landing must go on.
    const e2 = r.step(i({ local: { positionMs: 31_750, paused: true, bufferedAheadMs: 250 } }), 100)
    expect(kinds(e2)).toEqual(['playAt'])
  })
})

describe('landing', () => {
  const catchUp = (o: Over = {}) =>
    input({ gate: 'catch_up', local: withDrift(HARD_SEEK), ...o })

  it('computes the lead and clamps it', () => {
    expect(landingLead(0, 0)).toBe(MIN_LEAD)
    expect(landingLead(4000, 1800)).toBe(5250 + 1800)
    expect(landingLead(0, 1800)).toBe(MIN_LEAD + 1800)
    expect(landingLead(100_000, 0)).toBe(MAX_LEAD)
  })
  it('catch_up below HARD_SEEK does nothing, at it pauses and seeks to expected + lead', () => {
    expect(new Run().step(catchUp({ local: withDrift(1999) }), 0)).toEqual([])
    const e = new Run().step(catchUp({ seekEstimateMs: 4000, extraLeadMs: 1800 }), 0)
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 30_000 + 7050 }])
  })
  it('waits for the buffer, then playAt the target in server time', () => {
    const r = new Run()
    r.step(catchUp(), 0) // T = 33000
    const wait = { positionMs: 33_000, paused: true, bufferedAheadMs: 4999 }
    expect(r.step(catchUp({ serverNow: 22_000, local: wait }), 100)).toEqual([])
    expect(r.step(catchUp({ serverNow: 22_000, local: { ...wait, bufferedAheadMs: 5000, canPlay: false } }), 200)).toEqual([])
    const e = r.step(catchUp({ serverNow: 22_000, local: { ...wait, bufferedAheadMs: 5000 } }), 300)
    expect(e).toEqual([{ kind: 'playAt', serverMs: 22_000 + (33_000 - 31_000), positionMs: 33_000 }])
    expect(r.step(catchUp({ serverNow: 22_100, local: { ...wait, bufferedAheadMs: 5000 } }), 400)).toEqual([])
  })
  it('waits while seeking or when the player is not at the target', () => {
    const r = new Run()
    r.step(catchUp(), 0)
    const ok = { positionMs: 33_000, paused: true, bufferedAheadMs: 9000 }
    expect(r.step(catchUp({ local: { ...ok, seeking: true } }), 1)).toEqual([])
    expect(r.step(catchUp({ local: { ...ok, positionMs: 30_000 } }), 2)).toEqual([])
  })
  it('re-targets with doubled lead when the room passes T, up to the cap', () => {
    const r = new Run()
    r.step(catchUp(), 0) // lead 3000, T 33000
    const slow = { positionMs: 33_000, paused: true, bufferedAheadMs: 0 }
    // expected = 33000 at serverNow 24000
    expect(r.step(catchUp({ serverNow: 23_999, local: slow }), 1)).toEqual([])
    let e = r.step(catchUp({ serverNow: 24_000, local: slow }), 2)
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 33_000 + 6000 }])
    // T = 39000; expected passes it at serverNow 30000: lead 12000
    e = r.step(catchUp({ serverNow: 30_000, local: slow }), 3)
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 39_000 + 12_000 }])
    e = r.step(catchUp({ serverNow: 42_000, local: slow }), 4) // expected 51000
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 51_000 + 24_000 }])
    e = r.step(catchUp({ serverNow: 66_000, local: slow }), 5) // expected 75000
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 75_000 + MAX_LEAD }])
    e = r.step(catchUp({ serverNow: 96_000, local: slow }), 6) // expected 105000
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 105_000 + MAX_LEAD }])
  })
  it('does not play when ready but the room already passed T', () => {
    const r = new Run()
    r.step(catchUp(), 0)
    const e = r.step(catchUp({ serverNow: 24_000, local: { positionMs: 33_000, paused: true, bufferedAheadMs: 9000 } }), 1)
    expect(kinds(e)).toEqual(['pause', 'seek'])
  })
  it('starts over when the room position changes', () => {
    const r = new Run()
    r.step(catchUp(), 0)
    const paused = room({ rev: 2, phase: 'paused', position_ms: 5000 })
    const e = r.step(catchUp({ room: paused, local: { positionMs: 33_000, paused: true } }), 1)
    expect(e).toEqual([{ kind: 'seek', toMs: 5000 }])
    // Back to playing: a fresh landing, not the old one.
    const playing = room({ rev: 3, position_ms: 5000, anchor: 20_000 })
    const e2 = r.step(catchUp({ room: playing, serverNow: 41_000, local: { positionMs: 5000, paused: true } }), 2)
    expect(e2).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 5000 + 21_000 + LEAD }])
  })
  it('a room that pauses during the landing drops it: hold at the room position, then ready', () => {
    const r = new Run()
    r.step(catchUp(), 0) // T = 33000
    const ok = { positionMs: 33_000, paused: true, bufferedAheadMs: 9000 }
    expect(kinds(r.step(catchUp({ serverNow: 22_000, local: ok }), 1))).toEqual(['playAt'])
    // The landing has started playing when the room pauses at 31000.
    const pausedRoom = room({ rev: 2, phase: 'paused', position_ms: 31_000 })
    const mid = { positionMs: 33_400, paused: false, bufferedAheadMs: 9000 }
    expect(r.step(catchUp({ room: pausedRoom, serverNow: 22_400, local: mid }), 2)).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 31_000 }])
    expect(r.state.landing).toBeNull()
    const held = { positionMs: 31_000, paused: true, bufferedAheadMs: 9000 }
    expect(r.step(catchUp({ room: pausedRoom, serverNow: 22_500, local: held }), 3)).toEqual([{ kind: 'send', msg: { t: 'ready', rev: 2, position_ms: 31_000 } }])
    // The room plays again: a fresh landing, not the old one.
    const again = room({ rev: 3, position_ms: 31_000, anchor: 30_000 })
    const e = r.step(catchUp({ room: again, serverNow: 32_000, local: held }), 4)
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 31_000 + 2000 + LEAD }])
  })
  it('resumes normal drift handling once playing again', () => {
    const r = new Run()
    r.step(catchUp(), 0)
    const ok = { positionMs: 33_000, paused: true, bufferedAheadMs: 9000 }
    r.step(catchUp({ serverNow: 22_000, local: ok }), 1)
    expect(r.step(catchUp({ serverNow: 22_500, local: { ...ok, paused: true } }), 2)).toEqual([])
    expect(r.step(catchUp({ serverNow: 33_000, local: { ...ok, paused: false, positionMs: 42_000 } }), 3)).toEqual([])
  })
})

describe('joining', () => {
  const join = (o: Over = {}) => input({ gate: 'joining', ...o })

  it('lands when paused, without any prompt', () => {
    const e = new Run().step(join({ local: { paused: true, positionMs: 0 } }), 0)
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: 30_000 + LEAD }])
  })
  it('lands when playing but off by more than READY_TOL', () => {
    expect(kinds(new Run().step(join({ local: withDrift(501) }), 0))).toEqual(['pause', 'seek'])
  })
  it('sends in_sync once after SYNC_CONFIRM within READY_TOL', () => {
    const r = new Run()
    const i = (t: number, d = 500) => join({ serverNow: 21_000 + t, local: { positionMs: 30_000 + t - d } })
    expect(r.step(i(0), 0)).toEqual([])
    expect(r.step(i(1999), 1999)).toEqual([])
    const e = r.step(i(2000), 2000)
    expect(e).toEqual([{ kind: 'send', msg: { t: 'in_sync', position_ms: 32_000 - 500, at: 23_000 } }])
    expect(r.step(i(2500), 2500)).toEqual([])
  })
  it('restarts the confirm timer when drift leaves READY_TOL... by landing', () => {
    const r = new Run()
    r.step(join({ local: withDrift(0) }), 0)
    expect(kinds(r.step(join({ local: withDrift(501) }), 1000))).toEqual(['pause', 'seek'])
  })
  it('lands, plays and then confirms in_sync', () => {
    const r = new Run()
    r.step(join({ local: { paused: true, positionMs: 0 } }), 0) // T = 33000
    const ready = { paused: true, positionMs: 33_000, bufferedAheadMs: 6000 }
    expect(kinds(r.step(join({ serverNow: 22_000, local: ready }), 100))).toEqual(['playAt'])
    const playing = (t: number) => join({ serverNow: 24_000 + t, local: { positionMs: 33_000 + t } })
    expect(r.step(playing(0), 3000)).toEqual([])
    expect(r.step(playing(1999), 4999)).toEqual([])
    expect(kinds(r.step(playing(2000), 5000))).toEqual(['send'])
  })
  it('catch_up never sends in_sync or prompts', () => {
    const r = new Run()
    for (let t = 0; t < 20_000; t += 500) {
      expect(r.step(input({ gate: 'catch_up', local: withDrift(1500) }), t)).toEqual([])
    }
    const r2 = new Run()
    r2.step(input({ gate: 'catch_up', local: withDrift(3000) }), 0)
    for (let t = 500; t < 20_000; t += 500) {
      expect(kinds(r2.step(input({ gate: 'catch_up', local: withDrift(3000) }), t))).not.toContain('prompt')
    }
  })
})

describe('start residual', () => {
  const playing = { positionMs: 30_000, paused: false }
  const late = (ms: number) => input({ gate: 'normal', startResidualMs: ms, local: playing })
  it('lands once more when the start was over START_TOL off, from a room start', () => {
    const r = new Run()
    const sched = room({ anchor: 5000 })
    r.step(input({ room: sched, serverNow: 4000, local: { positionMs: 10_000, paused: true } }), 0)
    const e = r.step(input({ room: sched, serverNow: 5800, startResidualMs: START_TOL + 1, local: { positionMs: 10_700, paused: false } }), 800)
    expect(kinds(e)).toEqual(['pause', 'seek'])
    expect(r.state.relanded).toBe(true)
    expect(r.state.landing).not.toBeNull()
  })
  it('uses startTolMs instead of START_TOL when it is set', () => {
    const r = new Run()
    expect(r.step(input({ gate: 'normal', startResidualMs: 60, startTolMs: 30, local: playing }), 0).map((e) => e.kind)).toEqual(['pause', 'seek'])
    const q = new Run()
    expect(q.step(input({ gate: 'normal', startResidualMs: 60, local: playing }), 0)).toEqual([])
    expect(new Run().step(input({ gate: 'normal', startResidualMs: -40, startTolMs: 30, local: playing }), 0).map((e) => e.kind)).toEqual(['pause', 'seek'])
  })
  it('lands once more for a joining guest', () => {
    const r = new Run()
    const e = r.step(input({ gate: 'joining', startResidualMs: 150, local: playing }), 0)
    expect(kinds(e)).toEqual(['pause', 'seek'])
  })
  it('does nothing when the residual is under START_TOL', () => {
    const r = new Run()
    expect(r.step(late(START_TOL), 0)).toEqual([])
    expect(r.step(late(-60), 100)).toEqual([])
    expect(r.state.landing).toBeNull()
  })
  it('re-lands when the local player is ahead by more than START_TOL', () => {
    expect(kinds(new Run().step(late(-150), 0))).toEqual(['pause', 'seek'])
  })
  it('does not re-land a second time for the same landing', () => {
    const r = new Run()
    r.step(late(300), 0)
    // the re-landing plays, then reports another large residual
    const l = r.state.landing!
    const at = { positionMs: l.targetMs, paused: true, bufferedAheadMs: 9000 }
    expect(kinds(r.step(input({ serverNow: 21_000, local: at }), 100))).toEqual(['playAt'])
    r.step(input({ serverNow: 21_000 + l.leadMs, startResidualMs: 400, local: playing }), 200)
    expect(r.state.relanded).toBe(true)
    expect(kinds(r.step(late(400), 300))).toEqual([])
  })
  // A re-land whose play() did not take effect, and one that ends far from the room: both must end.
  const relandAndPlay = () => {
    const r = new Run()
    r.step(late(300), 0) // T = 30000 + LEAD, played after the next step
    const l = r.state.landing!
    const at = { positionMs: l.targetMs, paused: true, bufferedAheadMs: 9000 }
    expect(kinds(r.step(input({ serverNow: 21_000, local: at }), 100))).toEqual(['playAt'])
    return { r, l, at }
  }
  it('lands again, with a longer lead, when the re-land never starts playing', () => {
    const { r, l, at } = relandAndPlay()
    // The room is at T + PLAY_GRACE and the element is still paused.
    const serverNow = 21_000 + (l.targetMs - 30_000) + PLAY_GRACE
    expect(r.step(input({ serverNow: serverNow - 1, local: at }), 200)).toEqual([])
    const e = r.step(input({ serverNow, local: at }), 300)
    expect(e).toEqual([{ kind: 'pause' }, { kind: 'seek', toMs: l.targetMs + PLAY_GRACE + 2 * l.leadMs }])
    expect(r.state.landing).toMatchObject({ played: false, leadMs: 2 * l.leadMs })
  })
  it('corrects an offset of HARD_SEEK or more after a re-land after RELAND_CONFIRM, without the prompt', () => {
    const { r, l } = relandAndPlay()
    const off = (serverNow: number) => input({ serverNow, local: { positionMs: expectedPosition(room(), serverNow) - 4000, paused: false } }) // it plays, 4 s behind the room
    expect(r.step(off(21_000 + l.leadMs), 200)).toEqual([])
    expect(r.step(off(21_000 + l.leadMs + 500), 700)).toEqual([])
    const e = r.step(off(21_000 + l.leadMs + 1000), 200 + RELAND_CONFIRM)
    expect(kinds(e)).toEqual(['pause', 'seek'])
    expect(r.state.relanded).toBe(true) // and no third re-land from the start check
  })
  it('does not correct an offset after a re-land that is gone within RELAND_CONFIRM', () => {
    const { r, l } = relandAndPlay()
    const t = 21_000 + l.leadMs
    const at = (serverNow: number, d: number) => input({ serverNow, local: { positionMs: expectedPosition(room(), serverNow) - d, paused: false } })
    expect(r.step(at(t, 4000), 200)).toEqual([])
    expect(r.step(at(t + 500, 0), 700)).toEqual([])
    expect(r.step(at(t + 1200, 4000), 1400)).toEqual([])
  })
  it('keeps the prompt for a drift that no landing of ours caused', () => {
    const r = new Run()
    expect(r.step(input({ local: withDrift(4000) }), 0)).toEqual([])
    expect(kinds(r.step(input({ local: withDrift(4000) }), DRIFT_CONFIRM))).toEqual(['prompt'])
  })
})

describe('rate nudge', () => {
  const rateOf = (e: ReturnType<Run['step']>) => e.find((x) => x.kind === 'rate')
  // Steps every 500 ms with the same drift; `rate` is the element's rate in each step.
  const steady = (r: Run, drift: number, from: number, to: number, rate = 1) => {
    const out: (Effect | undefined)[] = []
    for (let t = from; t <= to; t += 500) out.push(rateOf(r.step(input({ canRate: true, local: { ...withDrift(drift), rate } }), t)))
    return out
  }
  it('the rate is proportional to the drift, at most MAX_NUDGE: behind plays faster, ahead plays slower', () => {
    expect(steady(new Run(), 200, 0, 1000).at(-1)).toEqual({ kind: 'rate', rate: 1 + 200 / RATE_WINDOW })
    expect(steady(new Run(), -160, 0, 1000).at(-1)).toEqual({ kind: 'rate', rate: 1 - 160 / RATE_WINDOW })
    expect(steady(new Run(), 1500, 0, 1000).at(-1)).toEqual({ kind: 'rate', rate: 1 + MAX_NUDGE })
    // While nudging, the rate follows the drift down.
    expect(rateOf(new Run().step(input({ canRate: true, local: { ...withDrift(80), rate: 1.05 } }), 0))).toEqual({ kind: 'rate', rate: 1.02 })
  })
  it('starts only when the smoothed drift stays above RATE_START for NUDGE_CONFIRM', () => {
    const r = new Run()
    expect(steady(r, 120, 0, NUDGE_CONFIRM - 1)).toEqual([undefined, undefined])
    expect(steady(r, 120, NUDGE_CONFIRM, NUDGE_CONFIRM)).toEqual([{ kind: 'rate', rate: 1.03 }])
  })
  it('one noisy reading starts nothing, and drift up to RATE_START is accepted', () => {
    const r = new Run()
    steady(r, 0, 0, 1000)
    expect(steady(r, 400, 1500, 1500)).toEqual([undefined])
    expect(steady(r, 0, 2000, 5000).every((x) => x === undefined)).toBe(true)
    expect(steady(new Run(), RATE_START, 0, 10_000).every((x) => x === undefined)).toBe(true)
  })
  it('stops below RATE_STOP, then rests NUDGE_REST before the next nudge', () => {
    const r = new Run()
    expect(steady(r, RATE_STOP - 1, 0, 0, 1.03)).toEqual([{ kind: 'rate', rate: 1 }])
    expect(steady(r, 200, 500, NUDGE_REST - 1).every((x) => x === undefined)).toBe(true)
    expect(steady(r, 200, NUDGE_REST, NUDGE_REST)).toEqual([{ kind: 'rate', rate: 1.05 }])
  })
  it('without canRate the rate stays 1, and a changed rate goes back to 1', () => {
    expect(rateOf(new Run().step(input({ local: withDrift(300) }), 0))).toBeUndefined()
    expect(rateOf(new Run().step(input({ local: { ...withDrift(300), rate: 1.03 } }), 0))).toEqual({ kind: 'rate', rate: 1 })
  })
  it('a paused room or a landing puts the rate back to 1', () => {
    const paused = input({ room: room({ phase: 'paused', position_ms: 30_000 }), local: { positionMs: 30_000, paused: true, rate: 1.03 } })
    expect(rateOf(new Run().step(paused, 0))).toEqual({ kind: 'rate', rate: 1 })
    const far = new Run().step(input({ gate: 'catch_up', canRate: true, local: { ...withDrift(HARD_SEEK), rate: 1.05 } }), 0)
    expect(far[0]).toEqual({ kind: 'rate', rate: 1 })
    expect(far.some((x) => x.kind === 'seek')).toBe(true)
  })
  it('a start error up to NUDGE_LIMIT is nudged, not re-landed, on a device that can change the rate', () => {
    const e = new Run().step(input({ canRate: true, startResidualMs: 300, local: withDrift(300) }), 0)
    expect(e.some((x) => x.kind === 'seek')).toBe(false)
    expect(rateOf(e)).toEqual({ kind: 'rate', rate: 1 + MAX_NUDGE })
    expect(new Run().step(input({ canRate: true, startResidualMs: NUDGE_LIMIT + 1, local: withDrift(600) }), 0).some((x) => x.kind === 'seek')).toBe(true)
    expect(new Run().step(input({ startResidualMs: 300, local: withDrift(300) }), 0).some((x) => x.kind === 'seek')).toBe(true)
  })
  it('a nudged start error starts at once, also below RATE_START', () => {
    expect(rateOf(new Run().step(input({ canRate: true, startResidualMs: 150, startTolMs: 40, local: withDrift(60) }), 0))).toEqual({ kind: 'rate', rate: 1.015 })
  })
})
