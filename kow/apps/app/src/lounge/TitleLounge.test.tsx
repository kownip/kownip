import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ToastProvider } from '@kow/shared'
import { PlayContext, type PlayFn } from '../player/context'
import { TitleLoungeAction } from './TitleLounge'
import { SessionContext, type LoungeSession } from './session'
import { LoungeContext, type Lounge } from './useLounge'
import { expectWire, makeLounge, makeMember, makeRoom } from './testing'

afterEach(cleanup)

function mount(lounge: Lounge | null, o: { entered?: boolean; play?: PlayFn } = {}) {
  const session: LoungeSession = { entered: o.entered ? { id: 'r1' } : null, enter: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(
    <QueryClientProvider client={new QueryClient()}>
      <ToastProvider>
        <SessionContext.Provider value={session}>
          <PlayContext.Provider value={o.play ?? (() => {})}>
            <LoungeContext.Provider value={lounge}><TitleLoungeAction itemId="m2" label="Arrival" sub="2016" /></LoungeContext.Provider>
          </PlayContext.Provider>
        </SessionContext.Provider>
      </ToastProvider>
    </QueryClientProvider>,
  )
}

const sam = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
const inRoom = (room = {}, me = makeMember()) => makeLounge({ room: makeRoom(room), memberId: me.id, members: [me, sam], send: vi.fn(expectWire) })
const names = () => screen.queryAllByRole('button').map((b) => b.getAttribute('aria-label'))

test('not in a room: Start a Lounge Room, as before', () => {
  mount(null)
  expect(names()).toEqual(['Start a Lounge Room'])
})

test('joining a room: no action until the room is known', () => {
  mount(makeLounge(), { entered: true })
  expect(names()).toEqual([])
})

test('the host in a room: Play in Lounge Room sends set_item with this title', () => {
  const l = inRoom({ item_id: 'm1' })
  mount(l)
  expect(names()).toEqual(['Play in Lounge Room'])
  fireEvent.click(screen.getByRole('button', { name: 'Play in Lounge Room' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'set_item', item_id: 'm2' })
})

test('the host of a room with no title sees Play in Lounge Room', () => {
  mount(inRoom({ item_id: null, file_id: null, phase: 'idle' }))
  expect(names()).toEqual(['Play in Lounge Room'])
})

test('the acting host sees Play in Lounge Room', () => {
  mount(inRoom({ item_id: 'm1', host: 'u9', acting_host: 'u1:d1' }))
  expect(names()).toEqual(['Play in Lounge Room'])
})

test("on the room's own title: Open player opens it", () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: 'm2' })
  mount(l, { play })
  expect(names()).toEqual(['Open player'])
  fireEvent.click(screen.getByRole('button', { name: 'Open player' }))
  expect(play).toHaveBeenCalledWith({ id: 'm2', title: 'Arrival', sub: '2016' })
  expect(l.send).not.toHaveBeenCalled()
})

test('a member who is not the host sees no Lounge action, on any title', () => {
  mount(inRoom({ item_id: 'm1', host: 'u9' }))
  expect(names()).toEqual([])
  cleanup()
  mount(inRoom({ item_id: 'm2', host: 'u9' }))
  expect(names()).toEqual([])
})

test('an error right after the choice shows as a toast; one that nobody asked for does not', () => {
  const l = inRoom({ item_id: 'm1' })
  const view = (lounge: Lounge) => (
    <QueryClientProvider client={new QueryClient()}>
      <ToastProvider>
        <LoungeContext.Provider value={lounge}><TitleLoungeAction itemId="m2" label="Arrival" /></LoungeContext.Provider>
      </ToastProvider>
    </QueryClientProvider>
  )
  const { rerender } = render(view(l))
  rerender(view({ ...l, problem: { code: 'no_file', n: 1 } }))
  expect(screen.queryByText('This title has no file to play.')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Play in Lounge Room' }))
  rerender(view({ ...l, problem: { code: 'no_file', n: 2 } }))
  expect(screen.getByText('This title has no file to play.')).toBeTruthy()
})
