import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { ToastProvider } from '@kow/shared'
import { PlayContext, type PlayFn } from '../player/context'
import { SetItemAnswers, useRoomPlay } from './roomPlay'
import { LoungeContext, type Lounge } from './useLounge'
import { expectWire, makeLounge, makeMember, makeRoom } from './testing'

afterEach(() => { cleanup(); vi.useRealTimers() })

function Button({ id }: { id: string | number }) {
  const play = useRoomPlay()
  return <button type="button" onClick={() => play({ id: id as string, title: 'T' })}>go</button>
}

const sam = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
const inRoom = (room = {}, me = makeMember()) => makeLounge({ room: makeRoom(room), memberId: me.id, members: [me, sam], send: vi.fn(expectWire) })

function mount(lounge: Lounge | null, play: PlayFn, id = 'm2') {
  const tree = (l: Lounge | null) => (
    <ToastProvider>
      <PlayContext.Provider value={play}>
        <LoungeContext.Provider value={l}><Button id={id} /><SetItemAnswers /></LoungeContext.Provider>
      </PlayContext.Provider>
    </ToastProvider>
  )
  const view = render(tree(lounge))
  return (l: Lounge | null) => view.rerender(tree(l))
}

test('outside a room, Play plays', () => {
  const play = vi.fn<PlayFn>()
  mount(null, play)
  fireEvent.click(screen.getByRole('button', { name: 'go' }))
  expect(play).toHaveBeenCalledWith({ id: 'm2', title: 'T' })
})

test('the host: another title goes to the room and opens no player', () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: 'm1' })
  mount(l, play)
  fireEvent.click(screen.getByRole('button', { name: 'go' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'set_item', item_id: 'm2' })
  expect(play).not.toHaveBeenCalled()
})

test('the host of a room with no title, and the acting host: also go to the room', () => {
  const l = inRoom({ item_id: null, file_id: null, phase: 'idle' })
  mount(l, vi.fn())
  fireEvent.click(screen.getByRole('button', { name: 'go' }))
  expect(l.send).toHaveBeenCalledWith({ t: 'set_item', item_id: 'm2' })
  cleanup()
  const a = inRoom({ item_id: 'm1', host: 'u9', acting_host: 'u1:d1' })
  mount(a, vi.fn())
  fireEvent.click(screen.getByRole('button', { name: 'go' }))
  expect(a.send).toHaveBeenCalled()
})

test("the room's own title opens the player", () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: 7 as unknown as string })
  mount(l, play, '7')
  fireEvent.click(screen.getByRole('button', { name: 'go' }))
  expect(play).toHaveBeenCalledWith({ id: '7', title: 'T' })
  expect(l.send).not.toHaveBeenCalled()
})

test('a member plays on their own', () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: 'm1', host: 'u9' })
  mount(l, play)
  fireEvent.click(screen.getByRole('button', { name: 'go' }))
  expect(play).toHaveBeenCalledWith({ id: 'm2', title: 'T' })
  expect(l.send).not.toHaveBeenCalled()
})

test('an error right after the choice shows as a toast; one that nobody asked for does not', () => {
  vi.useFakeTimers({ toFake: ['Date'], now: Date.now() + 60_000 }) // earlier tests asked a moment ago
  const l = inRoom({ item_id: 'm1' })
  const rerender = mount(l, vi.fn())
  rerender({ ...l, problem: { code: 'no_file', n: 1 } })
  expect(screen.queryByText('This title has no file to play.')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'go' }))
  rerender({ ...l, problem: { code: 'no_file', n: 2 } })
  expect(screen.getByText('This title has no file to play.')).toBeTruthy()
})

test('an answer shows once: not again on a render, and not again for a later choice', () => {
  vi.useFakeTimers({ now: Date.now() + 120_000 }) // earlier tests asked a moment ago
  const l = inRoom({ item_id: 'm1' })
  const rerender = mount(l, vi.fn())
  fireEvent.click(screen.getByRole('button', { name: 'go' }))
  const problem = { code: 'no_file', n: 1 }
  rerender({ ...l, problem })
  expect(screen.getByText('This title has no file to play.')).toBeTruthy()
  act(() => { vi.advanceTimersByTime(60_000) })
  expect(screen.queryByText('This title has no file to play.')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'go' }))
  rerender({ ...l, problem })
  expect(screen.queryByText('This title has no file to play.')).toBeNull()
})
