// Fixtures for component tests of the lounge UI.
import type { Lounge } from './useLounge'
import type { Member, Room } from './protocol'

export const settings = { name: 'Movie night', control: 'everyone', stall_policy: 'pause_once', auto_next: false, access: 'open', max_members: 8, gate_timeout_ms: 10_000 } as const

export const makeRoom = (o: Partial<Room> = {}): Room => ({
  rev: 3, name: 'Movie night', item_id: 'm1', file_id: 'f1', phase: 'paused', position_ms: 10_000, anchor: 0,
  settings: { ...settings }, host: 'u1', waiting_on: [], ...o,
})

export const makeMember = (o: Partial<Member> = {}): Member => ({
  id: 'u1:d1', user_id: 'u1', name: 'Alex', connected: true, gate: 'normal', stalled: false, own_access: true, ...o,
})

export const makeLounge = (o: Partial<Lounge> = {}): Lounge => ({
  room: null, members: [], memberId: null, drift: null, joinPrompt: null, sharePrompt: null, closed: null,
  mutedFallback: false, cannotSync: false, passOnly: false, connected: true, error: null, pending: false,
  send: () => {}, answerPrompt: () => {}, dismissJoinPrompt: () => {}, dismissSharePrompt: () => {},
  userGesture: () => {}, reportFailure: () => {}, serverNow: () => 0, ...o,
})
