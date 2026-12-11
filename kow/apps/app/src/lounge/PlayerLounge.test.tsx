import { afterEach, expect, test, vi } from 'vitest'
import type { ReactNode } from 'react'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { LoungeContext, type Lounge } from './useLounge'
import { MemberStrip, PlayerLounge, PromptQueue } from './PlayerLounge'
import { diffNotices, promptQueue, resolveJoinPrompt, upNextSeconds } from './roster'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { expectWire, makeLounge, makeMember, makeRoom } from './testing'

afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals() })

const withQuery = (ui: ReactNode) => <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>{ui}</QueryClientProvider>

const me = makeMember()
const sam = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
const room = (lounge: Partial<Lounge> = {}, r = {}) => makeLounge({ room: makeRoom(r), memberId: 'u1:d1', members: [me, sam], ...lounge })
const show = (l: Lounge) => render(<LoungeContext.Provider value={l}><PlayerLounge /></LoungeContext.Provider>)

test('queue order: share, join, up next, catching up, then drift', () => {
  expect(promptQueue({ sharePrompt: {}, joinPrompt: [], drift: 4000 })).toEqual(['share', 'join', 'drift'])
  expect(promptQueue({ sharePrompt: {}, joinPrompt: [], drift: 4000, upNext: true, catchUp: true })).toEqual(['share', 'join', 'next', 'catchup', 'drift'])
  expect(promptQueue({ sharePrompt: null, joinPrompt: null, drift: null })).toEqual([])
})

test('only one prompt shows at a time, the first in the queue', () => {
  const l = room({ joinPrompt: [sam], drift: 3000 })
  render(<PromptQueue lounge={l} />)
  expect(screen.getByRole('alertdialog', { name: 'Someone joined' })).toBeTruthy()
  expect(screen.queryByRole('alertdialog', { name: 'You are out of sync' })).toBeNull()
})

test('a guest sees the drift prompt but not the host questions', () => {
  render(<PromptQueue lounge={room({ joinPrompt: [sam], drift: 3000 }, { host: 'u2' })} />)
  expect(screen.getByRole('alertdialog', { name: 'You are out of sync' })).toBeTruthy()
})

test('join prompt: wait for them, or keep playing', () => {
  const l = room({ joinPrompt: [sam] })
  l.send = vi.fn(expectWire)
  l.dismissJoinPrompt = vi.fn()
  render(<PromptQueue lounge={l} />)
  fireEvent.click(screen.getByRole('button', { name: 'Wait for them' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'wait_for', member: 'u2:d2' })
  expect(l.dismissJoinPrompt).toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: 'Keep playing' }))
  expect(l.dismissJoinPrompt).toHaveBeenCalledTimes(2)
})

test('share prompt for a join: share or do not share', () => {
  const l = room({ sharePrompt: { t: 'share_prompt', kind: 'join', users: [{ user_id: 'u9', name: 'Kim' }], item_id: 'm1', shareable: true } })
  l.send = vi.fn(expectWire)
  l.dismissSharePrompt = vi.fn()
  render(<PromptQueue lounge={l} />)
  expect(screen.getByText(/Kim wants to join/)).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Share it' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'share_decision', user_id: 'u9', allow: true })
  expect(l.dismissSharePrompt).toHaveBeenCalled()
})

test('share prompt for the next episode: share, go without, or stop', () => {
  const l = room({ sharePrompt: { t: 'share_prompt', kind: 'next', users: [{ user_id: 'u9', name: 'Kim' }], item_id: 'm2', shareable: true } })
  l.send = vi.fn(expectWire)
  render(<PromptQueue lounge={l} />)
  fireEvent.click(screen.getByRole('button', { name: 'Go without them' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'next_decision', choice: 'without' })
  fireEvent.click(screen.getByRole('button', { name: 'Stop here' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'next_decision', choice: 'stop' })
  fireEvent.click(screen.getByRole('button', { name: 'Share it' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'next_decision', choice: 'share' })
})

test('a share prompt that cannot be shared offers no share button', () => {
  render(<PromptQueue lounge={room({ sharePrompt: { t: 'share_prompt', kind: 'join', users: [], item_id: 'm1', shareable: false } })} />)
  expect(screen.queryByRole('button', { name: 'Share it' })).toBeNull()
})

test('the drift prompt answers sync by itself when the countdown ends', () => {
  vi.useFakeTimers()
  const l = room({ drift: 8000 })
  l.answerPrompt = vi.fn()
  render(<PromptQueue lounge={l} />)
  expect(screen.getByText('You are 8 s behind the room.')).toBeTruthy()
  act(() => { vi.advanceTimersByTime(4000) })
  expect(l.answerPrompt).not.toHaveBeenCalled()
  act(() => { vi.advanceTimersByTime(1500) })
  expect(l.answerPrompt).toHaveBeenCalledWith('sync')
  expect(l.answerPrompt).toHaveBeenCalledTimes(1)
})

test('the drift prompt: stay here answers stay and stops the countdown', () => {
  vi.useFakeTimers()
  const l = room({ drift: 8000 })
  l.answerPrompt = vi.fn()
  render(<PromptQueue lounge={l} />)
  fireEvent.click(screen.getByRole('button', { name: 'Stay here' }))
  act(() => { vi.advanceTimersByTime(8000) })
  expect(l.answerPrompt).toHaveBeenCalledTimes(1)
  expect(l.answerPrompt).toHaveBeenCalledWith('stay')
})

test('the drift prompt: sync now answers once, also after the countdown would have ended', () => {
  vi.useFakeTimers()
  const l = room({ drift: 8000 })
  l.answerPrompt = vi.fn()
  render(<PromptQueue lounge={l} />)
  fireEvent.click(screen.getByRole('button', { name: 'Sync now (5)' }))
  act(() => { vi.advanceTimersByTime(8000) })
  expect(l.answerPrompt).toHaveBeenCalledTimes(1)
  expect(l.answerPrompt).toHaveBeenCalledWith('sync')
})

test('waiting screen names who the room waits for; the host can resume now', () => {
  const l = room({}, { phase: 'waiting', waiting_on: ['u2:d2'] })
  l.send = vi.fn(expectWire)
  show(l)
  expect(screen.getByText('Waiting for Sam…')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Resume now' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'resume_now' })
})

test('a guest sees the waiting names but no Resume now', () => {
  show(room({}, { phase: 'waiting', waiting_on: ['u2:d2'], host: 'u2' }))
  expect(screen.getByText('Waiting for Sam…')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Resume now' })).toBeNull()
})

test('the one waited for is told so, with no Resume now', () => {
  show(room({}, { phase: 'waiting', waiting_on: ['u1:d1'] }))
  expect(screen.getByText('The room is waiting for you.')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Resume now' })).toBeNull()
})

test('a member without access waits for the host to share', () => {
  show(makeLounge({ pending: true }))
  expect(screen.getByText('Waiting for the host to share this title with you.')).toBeTruthy()
})

test('a muted start asks for a tap', () => {
  const l = room({ mutedFallback: true })
  l.userGesture = vi.fn()
  show(l)
  fireEvent.click(screen.getByRole('button', { name: 'Tap to unmute' }))
  expect(l.userGesture).toHaveBeenCalled()
})

test('member strip: four faces, the rest as +N, and marks in the label', () => {
  const many = Array.from({ length: 7 }, (_, i) => makeMember({ id: `u${i}:d`, user_id: `u${i}`, name: `P${i}`, connected: i !== 1, stalled: i === 2 }))
  render(<MemberStrip members={many} room={makeRoom()} />)
  expect(screen.getAllByRole('listitem')).toHaveLength(5)
  expect(screen.getByText('+3')).toBeTruthy()
  expect(screen.getByText('P1, Offline')).toBeTruthy()
  expect(screen.getByText('P2, Behind')).toBeTruthy()
  expect(screen.getByText('P0')).toBeTruthy()
})

const snap = (members = [me, sam], r = {}) => ({ members, room: makeRoom({ rev: 1, phase: 'playing', ...r }) })
const next = (r = {}, members = [me, sam]) => ({ members, room: makeRoom({ rev: 2, phase: 'playing', ...r }) })

test('notices name who joined or left', () => {
  expect(diffNotices({ members: [me], room: null }, { members: [me, sam], room: null }, 'u1:d1')).toEqual(['Sam joined'])
  expect(diffNotices({ members: [me, sam], room: null }, { members: [me], room: null }, 'u1:d1')).toEqual(['Sam left'])
  expect(diffNotices({ members: [], room: null }, { members: [me], room: null }, 'u1:d1')).toEqual([])
})

test('notices name the member who paused, resumed or skipped', () => {
  expect(diffNotices(snap(), next({ phase: 'paused', changed_by: 'u2:d2' }), 'u1:d1')).toEqual(['Sam paused'])
  expect(diffNotices(snap([me, sam], { phase: 'paused' }), next({ changed_by: 'u2:d2' }), 'u1:d1')).toEqual(['Sam resumed'])
  expect(diffNotices(snap([me, sam], { phase: 'paused' }), next({ phase: 'paused', position_ms: 724_000, changed_by: 'u2:d2' }), 'u1:d1')).toEqual(['Sam skipped to 12:04'])
  expect(diffNotices(snap([me, sam], { up_next: { item_id: 'm2' } }), next({ item_id: 'm2', changed_by: 'u2:d2' }), 'u1:d1')).toEqual(['Sam started the next episode'])
  expect(diffNotices(snap(), next({ item_id: 'm2', changed_by: 'u2:d2' }), 'u1:d1')).toEqual(['Sam changed the title'])
  expect(diffNotices(snap([me, sam], { item_id: null, file_id: null, phase: 'idle' }), next({ item_id: 'm2', changed_by: 'u2:d2' }), 'u1:d1')).toEqual(['Sam chose a title'])
})

test('no notice for your own change', () => {
  expect(diffNotices(snap(), next({ phase: 'paused', changed_by: 'u1:d1' }), 'u1:d1')).toEqual([])
})

test('an automatic change keeps the nameless text', () => {
  expect(diffNotices(snap(), next({ phase: 'waiting' }), 'u1:d1')).toEqual(['Waiting for the room'])
  expect(diffNotices(snap([me, sam], { phase: 'waiting' }), next(), 'u1:d1')).toEqual(['Playing again'])
})

test('a notice shows for a few seconds', () => {
  vi.useFakeTimers()
  const first = room()
  const view = render(<LoungeContext.Provider value={first}><PlayerLounge /></LoungeContext.Provider>)
  const third = makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' })
  view.rerender(<LoungeContext.Provider value={{ ...first, members: [me, sam, third] }}><PlayerLounge /></LoungeContext.Provider>)
  expect(screen.getByText('Kim joined')).toBeTruthy()
  act(() => { vi.advanceTimersByTime(4100) })
  expect(screen.queryByText('Kim joined')).toBeNull()
})

test('join prompt: moss names members by id, and an empty list withdraws it', () => {
  const members = [makeMember(), makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' })]
  expect(resolveJoinPrompt(['u3:d3'], members)?.map((m) => m.name)).toEqual(['Kim'])
  expect(resolveJoinPrompt([], members)).toBeNull()
  expect(resolveJoinPrompt(['gone'], members)).toBeNull()
})

const upNext = (at: number) => ({ up_next: { item_id: 'm2', at } })

test('up next counts down from the room clock and anyone sees it', () => {
  expect(upNextSeconds(makeRoom(upNext(10_000)), 3500)).toBe(7)
  expect(upNextSeconds(makeRoom(upNext(10_000)), 12_000)).toBe(0)
  expect(upNextSeconds(makeRoom({ up_next: { item_id: 'm2' } }), 0)).toBeNull()
  vi.useFakeTimers()
  let now = 0
  const l = room({ serverNow: () => now }, { phase: 'ended', host: 'u2', ...upNext(10_000) })
  render(<PromptQueue lounge={l} />)
  expect(screen.getByRole('alertdialog', { name: 'Up next' })).toBeTruthy()
  expect(screen.getByText('Next episode in 10 s.')).toBeTruthy()
  now = 4000
  act(() => { vi.advanceTimersByTime(1000) })
  expect(screen.getByText('Next episode in 6 s.')).toBeTruthy()
})

test('up next: Play now and Cancel send next_now and cancel_next', () => {
  const l = room({ serverNow: () => 0 }, { phase: 'ended', ...upNext(10_000) })
  l.send = vi.fn(expectWire)
  render(<PromptQueue lounge={l} />)
  fireEvent.click(screen.getByRole('button', { name: 'Play now' }))
  expect(l.send).toHaveBeenLastCalledWith({ t: 'next_now' })
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(l.send).toHaveBeenLastCalledWith({ t: 'cancel_next' })
})

test('up next: the buttons are off for a member when only the host controls playback', () => {
  const l = room({ serverNow: () => 0 }, { phase: 'ended', host: 'u2', settings: { ...makeRoom().settings, control: 'host' }, ...upNext(10_000) })
  l.send = vi.fn(expectWire)
  render(<PromptQueue lounge={l} />)
  expect((screen.getByRole('button', { name: 'Play now' }) as HTMLButtonElement).disabled).toBe(true)
  expect((screen.getByRole('button', { name: 'Cancel' }) as HTMLButtonElement).disabled).toBe(true)
  // With control for everyone the same member may answer.
  cleanup()
  render(<PromptQueue lounge={room({ serverNow: () => 0 }, { phase: 'ended', host: 'u2', ...upNext(10_000) })} />)
  expect((screen.getByRole('button', { name: 'Play now' }) as HTMLButtonElement).disabled).toBe(false)
})

test('the room card says which episodes are not in the library, and keeps its text and countdown without a note', () => {
  const l = room({}, { phase: 'ended', host: 'u2', ...upNext(10_000) })
  const { rerender } = render(<PromptQueue lounge={l} upNextNote="S1 E4 is not in your library. Up next: S1 E5." />)
  expect(screen.getByRole('alertdialog', { name: 'Up next' })).toHaveTextContent('S1 E4 is not in your library. Up next: S1 E5.Next episode in')
  rerender(<PromptQueue lounge={l} />)
  expect(screen.getByRole('alertdialog', { name: 'Up next' }).querySelectorAll('p')).toHaveLength(1)
})

test('a room with no countdown shows no up next prompt', () => {
  render(<PromptQueue lounge={room({}, { phase: 'ended', up_next: { item_id: 'm2' } })} />)
  expect(screen.queryByRole('alertdialog', { name: 'Up next' })).toBeNull()
})

test('a member on their own is told so and can rejoin', () => {
  const alone = makeMember({ gate: 'catch_up' })
  const l = room({ members: [alone, sam] })
  l.send = vi.fn(expectWire)
  render(<PromptQueue lounge={l} />)
  expect(screen.getByText('Catching up on your own.')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Rejoin the room' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'rejoin_gate' })
})

test('catching up on your own is not shown to a member who is in sync', () => {
  render(<PromptQueue lounge={room()} />)
  expect(screen.queryByText('Catching up on your own.')).toBeNull()
})

test('share prompt for an item: share with them, continue without them, or cancel', () => {
  const l = room({ sharePrompt: { t: 'share_prompt', kind: 'item', users: [{ user_id: 'u2', name: 'Sam' }], item_id: 'm2', shareable: true } })
  l.send = vi.fn(expectWire)
  l.dismissSharePrompt = vi.fn()
  vi.stubGlobal('fetch', vi.fn(async () => new Response('{}', { status: 500 })))
  render(withQuery(<PromptQueue lounge={l} />))
  expect(screen.getByRole('alertdialog', { name: 'Share this title' }).textContent).toContain("Sam can't access this title.")
  fireEvent.click(screen.getByRole('button', { name: 'Share with them' }))
  expect(l.send).toHaveBeenLastCalledWith({ t: 'next_decision', choice: 'share' })
  fireEvent.click(screen.getByRole('button', { name: 'Continue without them' }))
  expect(l.send).toHaveBeenLastCalledWith({ t: 'next_decision', choice: 'without' })
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(l.send).toHaveBeenLastCalledWith({ t: 'next_decision', choice: 'stop' })
  expect(l.dismissSharePrompt).toHaveBeenCalledTimes(3)
})

test('share prompt for an item names the title, looked up by item id; Share is hidden when the library cannot be shared', async () => {
  const fetchMock = vi.fn(async () => new Response(JSON.stringify({ id: 'm2', title: 'Arrival' }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
  vi.stubGlobal('fetch', fetchMock)
  render(withQuery(<PromptQueue lounge={room({ sharePrompt: { t: 'share_prompt', kind: 'item', users: [{ user_id: 'u2', name: 'Sam' }], item_id: 'm2', shareable: false } })} />))
  await screen.findByText('Arrival')
  expect(screen.getByRole('alertdialog', { name: 'Share this title' }).textContent).toBe("Sam can't access Arrival.Continue without themCancel")
  expect(screen.queryByRole('button', { name: 'Share with them' })).toBeNull()
  expect(String((fetchMock.mock.calls[0] as unknown[])[0])).toContain('/api/v1/movies/m2')
})

test('not_shareable shows as a short notice in the player', () => {
  const l = room({ problem: { code: 'not_shareable', n: 1 } })
  show(l)
  expect(screen.getByRole('status').textContent).toBe('This library cannot be shared.')
})

test('not_shareable shows for a few seconds, again for a new answer, and a join takes its place', () => {
  vi.useFakeTimers()
  const first = room()
  const tree = (l: Partial<Lounge>) => <LoungeContext.Provider value={{ ...first, ...l }}><PlayerLounge /></LoungeContext.Provider>
  const view = render(tree({}))
  const text = () => screen.queryByRole('status')?.textContent ?? null
  const wait = (ms: number) => act(() => { vi.advanceTimersByTime(ms) })
  const problem = { code: 'not_shareable', n: 1 }
  view.rerender(tree({ problem }))
  expect(text()).toBe('This library cannot be shared.')
  wait(3900)
  expect(text()).toBe('This library cannot be shared.')
  view.rerender(tree({ problem })) // a render is not a new answer: the time goes on
  wait(200)
  expect(text()).toBeNull()
  view.rerender(tree({ problem: { code: 'not_shareable', n: 2 } }))
  wait(3000)
  view.rerender(tree({ problem: { code: 'not_shareable', n: 3 } })) // the same text again: the time starts again
  wait(3000)
  expect(text()).toBe('This library cannot be shared.')
  const members = [me, sam, makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' })]
  view.rerender(tree({ problem: { code: 'not_shareable', n: 4 }, members }))
  expect(text()).toBe('Kim joined')
  wait(4100)
  expect(text()).toBeNull()
  view.rerender(tree({ problem: { code: 'no_file', n: 5 }, members }))
  expect(text()).toBeNull()
})

test('a room with no title has no waiting screen and no question about the next episode', () => {
  show(room({}, { item_id: null, file_id: null, phase: 'idle' }))
  expect(screen.queryByRole('alertdialog')).toBeNull()
})
