import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { PlayContext, type PlayFn } from '../player/context'
import { LoungeBridge } from './LoungeBridge'

let itemId: number | string | null = 42
vi.mock('./useLounge', () => ({ useLounge: () => ({ room: { item_id: itemId } }) }))
let resolveCurrent: (v: unknown) => void = () => {}
vi.mock('./api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./api')>()),
  currentLounge: vi.fn(() => new Promise((r) => { resolveCurrent = r })),
}))

afterEach(() => { cleanup(); itemId = 42 })

test('opens the player once even when the play function changes while the room is fetched', async () => {
  const client = new QueryClient()
  const first = vi.fn<PlayFn>()
  const second = vi.fn<PlayFn>()
  const tree = (play: PlayFn) => (
    <QueryClientProvider client={client}>
      <PlayContext.Provider value={play}><LoungeBridge /></PlayContext.Provider>
    </QueryClientProvider>
  )
  const { rerender } = render(tree(first))
  // The join page goes home and the player host renders again: a new `play` while the fetch is in flight.
  rerender(tree(second))
  await act(async () => { resolveCurrent({ item: { title: 'Movie' } }) })
  expect(first).not.toHaveBeenCalled()
  expect(second).toHaveBeenCalledTimes(1)
  expect(second).toHaveBeenCalledWith({ id: '42', title: 'Movie' })
})

const withClient = (client: QueryClient, play: PlayFn) => (
  <QueryClientProvider client={client}>
    <PlayContext.Provider value={play}><LoungeBridge /></PlayContext.Provider>
  </QueryClientProvider>
)

test('a new title replaces the player; the same one does not open it again', async () => {
  const client = new QueryClient()
  const play = vi.fn<PlayFn>()
  const { rerender } = render(withClient(client, play))
  await act(async () => { resolveCurrent({ item: { title: 'Dune' } }) })
  expect(play).toHaveBeenLastCalledWith({ id: '42', title: 'Dune' })
  itemId = 42
  rerender(withClient(client, play))
  expect(play).toHaveBeenCalledTimes(1)
  itemId = 43
  rerender(withClient(client, play))
  await act(async () => { resolveCurrent({ item: { title: 'Arrival' } }) })
  expect(play).toHaveBeenCalledTimes(2)
  expect(play).toHaveBeenLastCalledWith({ id: '43', title: 'Arrival' })
})

test('a room with no title opens nothing, and its first title then opens the player', async () => {
  const client = new QueryClient()
  const play = vi.fn<PlayFn>()
  itemId = null
  const { rerender } = render(withClient(client, play))
  await act(async () => {})
  expect(play).not.toHaveBeenCalled()
  itemId = 50
  rerender(withClient(client, play))
  await act(async () => { resolveCurrent({ item: { title: 'Heat' } }) })
  expect(play).toHaveBeenCalledWith({ id: '50', title: 'Heat' })
})
