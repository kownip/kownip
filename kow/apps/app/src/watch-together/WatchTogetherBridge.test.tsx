import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { OpenItemContext, PlayContext, type PlayFn } from '../player/context'
import { WatchTogetherBridge, useJoinNotice } from './WatchTogetherBridge'
import { WatchTogetherContext, type WatchTogether } from './useWatchTogether'
import { makeWatchTogether, makeMember, makeRoom } from './testing'
import { SessionContext, type WatchTogetherSession } from './session'

let resolveCurrent: (v: unknown) => void = () => {}
vi.mock('../queries/watchTogether', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../queries/watchTogether')>()),
  currentWatchTogetherRoom: vi.fn(() => new Promise((r) => { resolveCurrent = r })),
}))

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const host = makeMember({ id: 'u1:d1', user_id: 'u1', name: 'Alex' })
const guest = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
/** The room as `me` sees it. `item` null: no title. */
const roomOf = (item: string | null, me = guest, o = {}): WatchTogether => makeWatchTogether({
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
  const tree = (watchTogether: WatchTogether | null, open: string | null = null) => (
    <QueryClientProvider client={client}>
      <PlayContext.Provider value={play}>
        <OpenItemContext.Provider value={open}>
          <WatchTogetherContext.Provider value={watchTogether}><WatchTogetherBridge><Probe /></WatchTogetherBridge></WatchTogetherContext.Provider>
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
  const session: WatchTogetherSession = { entered: { id: 'r1', auto: true }, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  const tree = (me = guest) => (
    <QueryClientProvider client={client}>
      <PlayContext.Provider value={play}>
        <SessionContext.Provider value={session}>
          <WatchTogetherContext.Provider value={roomOf('42', me)}><WatchTogetherBridge><Probe /></WatchTogetherBridge></WatchTogetherContext.Provider>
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

test('when the room title is already open (e.g. reload on /watch/:id), opens nothing and shows no Join notice', async () => {
  const play = vi.fn<PlayFn>()
  const client = new QueryClient()
  const session: WatchTogetherSession = { entered: { id: 'r1', auto: true }, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(
    <QueryClientProvider client={client}>
      <PlayContext.Provider value={play}>
        <OpenItemContext.Provider value="42">
          <SessionContext.Provider value={session}>
            <WatchTogetherContext.Provider value={roomOf('42', host)}><WatchTogetherBridge><Probe /></WatchTogetherBridge></WatchTogetherContext.Provider>
          </SessionContext.Provider>
        </OpenItemContext.Provider>
      </PlayContext.Provider>
    </QueryClientProvider>,
  )
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: '42', title: 'Dune' } }) })
  expect(play).not.toHaveBeenCalled()
  expect(screen.getByText('no notice')).toBeTruthy()
})

test('on mobile, starting playback in the room pops up a Join notification banner with Join and Dismiss', async () => {
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({
    matches: query.includes('max-width: 860px'),
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  })))
  const play = vi.fn<PlayFn>()
  const tree = setup(play)
  const { rerender } = render(tree(roomOf(null)))
  // Playback starts while the mobile user is in the idle room.
  rerender(tree(roomOf('42')))
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: '42', title: 'SPY x FAMILY S01E01 - Operation Strix' } }) })
  const banner = document.querySelector('.wt-mob-notice') as HTMLElement
  expect(banner).toBeTruthy()
  expect(banner.textContent).toContain('Alex started playing')
  expect(banner.textContent).toContain('SPY x FAMILY · S1 E1')

  // Swiping the banner horizontally dismisses it without opening the player.
  fireEvent.pointerDown(banner, { pointerId: 1, clientX: 200, clientY: 80 })
  fireEvent.pointerMove(banner, { pointerId: 1, clientX: 90, clientY: 82 })
  fireEvent.pointerUp(banner, { pointerId: 1, clientX: 90, clientY: 82 })
  expect(document.querySelector('.wt-mob-notice')).toBeNull()
  expect(play).not.toHaveBeenCalled()

  // A new title starting brings the notification back; Join opens the player.
  rerender(tree(roomOf('43')))
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: '43', title: 'Arrival' } }) })
  expect(document.querySelector('.wt-mob-notice')).toBeTruthy()
  fireEvent.click(document.querySelector('.wt-mob-notice-join')!)
  expect(play).toHaveBeenCalledWith({ id: '43', title: 'Arrival' })
  expect(document.querySelector('.wt-mob-notice')).toBeNull()
})

test("in a room entered by itself, the host's own Play of the title this tab already shows claims the room; another member's change does not", async () => {
  // A ghost room otherwise: the open player is not the room's, so it never sends `here`, and its Close sends no `clear_item`.
  const play = vi.fn<PlayFn>()
  const client = new QueryClient()
  const claim = vi.fn()
  const session: WatchTogetherSession = { entered: { id: 'r1', auto: true }, enter: vi.fn(), claim, exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  const tree = (w: WatchTogether) => (
    <QueryClientProvider client={client}>
      <PlayContext.Provider value={play}>
        <OpenItemContext.Provider value="e2">
          <SessionContext.Provider value={session}>
            <WatchTogetherContext.Provider value={w}><WatchTogetherBridge><Probe /></WatchTogetherBridge></WatchTogetherContext.Provider>
          </SessionContext.Provider>
        </OpenItemContext.Provider>
      </PlayContext.Provider>
    </QueryClientProvider>
  )
  // Another member sets the title this tab shows: the tab stays the person's own player.
  const first = render(tree(roomOf('e1', host)))
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: 'e1', title: 'Pilot' } }) })
  first.rerender(tree(roomOf('e2', host, { changed_by: 'u2:d2' })))
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: 'e2', title: 'Middle' } }) })
  expect(claim).not.toHaveBeenCalled()
  cleanup()

  // The host's own Play (Play now on the title page) sets it: that is a join.
  const { rerender } = render(tree(roomOf('e1', host)))
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: 'e1', title: 'Pilot' } }) })
  expect(claim).not.toHaveBeenCalled()
  rerender(tree(roomOf('e2', host, { changed_by: 'u1:d1' })))
  await act(async () => { resolveCurrent({ id: 'r1', item: { id: 'e2', title: 'Middle' } }) })
  expect(claim).toHaveBeenCalledTimes(1)
  expect(play).not.toHaveBeenCalled() // the tab already shows it: nothing opens again
  expect(screen.getByText('no notice')).toBeTruthy()
})
