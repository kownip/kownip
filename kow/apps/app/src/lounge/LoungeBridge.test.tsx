import { StrictMode } from 'react'
import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { OpenItemContext, PlayContext, type PlayFn } from '../player/context'
import { LoungeBridge, useJoinNotice } from './LoungeBridge'
import { LoungeContext, type Lounge } from './useLounge'
import { makeLounge, makeMember, makeRoom } from './testing'
import { SessionContext, type LoungeSession } from './session'

let resolveCurrent: (v: unknown) => void = () => {}
vi.mock('../queries/lounges', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../queries/lounges')>()),
  currentLounge: vi.fn(() => new Promise((r) => { resolveCurrent = r })),
}))

afterEach(() => { cleanup() })

const host = makeMember({ id: 'u1:d1', user_id: 'u1', name: 'Alex' })
const guest = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
/** The room as `me` sees it. `item` null: no title. */
const roomOf = (item: string | null, me = guest, o = {}): Lounge => makeLounge({
  room: makeRoom({ item_id: item, file_id: item ? 'f' : null, phase: item ? 'paused' : 'idle', host: 'u1', changed_by: 'u1:d1', ...o }),
  members: [host, guest], memberId: me.id,
})

function Probe() {
  const { notice, join } = useJoinNotice()
  if (!notice) return <p>no notice</p>
  return (
    <div>
      <p>{notice.by ? `${notice.by} started ${notice.title}` : `Join ${notice.title}`}</p>
      <button type="button" onClick={join}>Join</button>
    </div>
  )
}

function setup(play: PlayFn) {
  const client = new QueryClient()
  const tree = (lounge: Lounge | null, open: string | null = null) => (
    <QueryClientProvider client={client}>
      <PlayContext.Provider value={play}>
        <OpenItemContext.Provider value={open}>
          <LoungeContext.Provider value={lounge}><LoungeBridge><Probe /></LoungeBridge></LoungeContext.Provider>
        </OpenItemContext.Provider>
      </PlayContext.Provider>
    </QueryClientProvider>
  )
  return tree
}

test('the first title after a join opens the player once, even when the play function changes meanwhile', async () => {
  const first = vi.fn<PlayFn>()
  const second = vi.fn<PlayFn>()
  const client = new QueryClient()
  const tree = (play: PlayFn) => (
    <QueryClientProvider client={client}>
      <PlayContext.Provider value={play}><LoungeContext.Provider value={roomOf('42')}><LoungeBridge /></LoungeContext.Provider></PlayContext.Provider>
    </QueryClientProvider>
  )
  const { rerender } = render(tree(first))
  rerender(tree(second))
  await act(async () => { resolveCurrent({ item: { title: 'Movie' } }) })
  expect(first).not.toHaveBeenCalled()
  expect(second).toHaveBeenCalledTimes(1)
  expect(second).toHaveBeenCalledWith({ id: '42', title: 'Movie' })
})

test('the host: a new title opens the player at once', async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const { rerender } = render(tree(roomOf(null, host)))
  await act(async () => {})
  expect(play).not.toHaveBeenCalled()
  rerender(tree(roomOf('50', host)))
  await act(async () => { resolveCurrent({ item: { title: 'Heat' } }) })
  expect(play).toHaveBeenCalledWith({ id: '50', title: 'Heat' })
  expect(screen.getByText('no notice')).toBeTruthy()
})

test('the pill offers Join whenever this device does not show the room title: the host closed the player', async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const { rerender } = render(tree(roomOf(null, host)))
  await act(async () => {})
  rerender(tree(roomOf('50', host)))
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: '50', title: 'Heat' } }) })
  expect(play).toHaveBeenCalledTimes(1)
  expect(screen.getByText('no notice')).toBeTruthy() // opening: no Join while the player loads
  rerender(tree(roomOf('50', host), '50'))
  expect(screen.getByText('no notice')).toBeTruthy()
  rerender(tree(roomOf('50', host), null)) // the player is closed
  expect(screen.getByText('Join Heat')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Join' }))
  expect(play).toHaveBeenCalledTimes(2)
  expect(screen.getByText('no notice')).toBeTruthy()
})

test('a member with no player open gets the notice instead; Join opens the player', async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const { rerender } = render(tree(roomOf(null)))
  await act(async () => {})
  rerender(tree(roomOf('50')))
  await act(async () => { resolveCurrent({ item: { title: 'Heat' } }) })
  expect(play).not.toHaveBeenCalled()
  expect(screen.getByText('Alex started Heat')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Join' }))
  expect(play).toHaveBeenCalledWith({ id: '50', title: 'Heat' })
  expect(screen.getByText('no notice')).toBeTruthy()
})

test('a newer title replaces the notice', async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const { rerender } = render(tree(roomOf('49')))
  await act(async () => { resolveCurrent({ item: { title: 'First' } }) }) // the join opens the first title
  rerender(tree(roomOf('50')))
  await act(async () => { resolveCurrent({ item: { title: 'Heat' } }) })
  expect(screen.getByText('Alex started Heat')).toBeTruthy()
  rerender(tree(roomOf('51')))
  await act(async () => { resolveCurrent({ item: { title: 'Ronin' } }) })
  expect(screen.getByText('Alex started Ronin')).toBeTruthy()
  expect(play).toHaveBeenCalledTimes(1)
})

test("a member whose player shows the room's previous title switches to the new one", async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const { rerender } = render(tree(roomOf('49'), '49'))
  await act(async () => { resolveCurrent({ item: { title: 'Ep 1' } }) })
  expect(play).toHaveBeenCalledTimes(1)
  rerender(tree(roomOf('50'), '49'))
  await act(async () => { resolveCurrent({ item: { title: 'Ep 2' } }) })
  expect(play).toHaveBeenCalledTimes(2)
  expect(play).toHaveBeenLastCalledWith({ id: '50', title: 'Ep 2' })
  expect(screen.getByText('no notice')).toBeTruthy()
})

test('the same title does not open the player again, and leaving the room drops the notice', async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const { rerender } = render(tree(roomOf('42')))
  await act(async () => { resolveCurrent({ item: { title: 'Dune' } }) })
  rerender(tree(roomOf('42')))
  expect(play).toHaveBeenCalledTimes(1)
  rerender(tree(roomOf('43')))
  await act(async () => { resolveCurrent({ item: { title: 'Arrival' } }) })
  expect(screen.getByText('Alex started Arrival')).toBeTruthy()
  rerender(tree(null))
  expect(screen.getByText('no notice')).toBeTruthy()
})

test('a room entered by itself (a reload) opens no player for its title, also for the host: the join notice asks', async () => {
  const play = vi.fn<PlayFn>()
  const client = new QueryClient()
  const session: LoungeSession = { entered: { id: 'r1', auto: true }, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  const tree = (me = guest) => (
    <QueryClientProvider client={client}>
      <PlayContext.Provider value={play}>
        <SessionContext.Provider value={session}>
          <LoungeContext.Provider value={roomOf('42', me)}><LoungeBridge><Probe /></LoungeBridge></LoungeContext.Provider>
        </SessionContext.Provider>
      </PlayContext.Provider>
    </QueryClientProvider>
  )
  render(tree())
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: '42', title: 'Dune' } }) })
  expect(play).not.toHaveBeenCalled()
  expect(screen.getByText('Alex started Dune')).toBeTruthy()
  cleanup()
  render(tree(host))
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: '42', title: 'Dune' } }) })
  expect(play).not.toHaveBeenCalled()
})

test('strict mode: the first title opens the player once', async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const view = render(<StrictMode>{tree(null)}</StrictMode>)
  view.rerender(<StrictMode>{tree(roomOf('m1'))}</StrictMode>)
  await act(async () => resolveCurrent({ item: { id: 'm1', title: 'Heat' } }))
  expect(play).toHaveBeenCalledExactlyOnceWith({ id: 'm1', title: 'Heat' })
})

test('a title that changes again before its name arrives: only the last one opens', async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const view = render(tree(roomOf('m1', host)))
  view.rerender(tree(roomOf('m2', host)))
  await act(async () => resolveCurrent({ item: { id: 'm2', title: 'Ronin' } }))
  expect(play.mock.calls.map(([p]) => p.id)).toEqual(['m2'])
})

test('a room that goes away before the name arrives opens nothing, and offers nothing', async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const view = render(tree(roomOf('m1')))
  const answer = resolveCurrent
  view.rerender(tree(null))
  await act(async () => answer({ item: { id: 'm1', title: 'Heat' } }))
  expect(play).not.toHaveBeenCalled()
  expect(screen.getByText('no notice')).toBeTruthy()
})

test('back in the same room on the same title: the notice of the last visit is gone', async () => {
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const view = render(tree(roomOf(null)))
  view.rerender(tree(roomOf('m1')))
  await act(async () => resolveCurrent({ item: { id: 'm1', title: 'Heat' } }))
  expect(screen.getByText('Alex started Heat')).toBeTruthy()
  view.rerender(tree(null))
  view.rerender(tree(roomOf('m1')))
  expect(screen.getByText('no notice')).toBeTruthy()
  await act(async () => resolveCurrent({ item: { id: 'm1', title: 'Heat' } }))
  expect(play).toHaveBeenCalledExactlyOnceWith({ id: 'm1', title: 'Heat' })
})
