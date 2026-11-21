import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { PlayContext, type PlayFn } from '../player/context'
import { LoungeBridge } from './LoungeBridge'

vi.mock('./useLounge', () => ({ useLounge: () => ({ room: { item_id: 42 } }) }))
let resolveCurrent: (v: unknown) => void = () => {}
vi.mock('./api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./api')>()),
  currentLounge: vi.fn(() => new Promise((r) => { resolveCurrent = r })),
}))

afterEach(cleanup)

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
