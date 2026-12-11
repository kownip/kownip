import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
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
