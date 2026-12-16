import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ToastProvider } from '@kow/shared'
import { WatchTogetherContext } from '../useWatchTogether'
import { makeWatchTogether, makeMember, makeRoom, settings } from '../testing'
import type { QueueAdds, Room } from '../protocol'
import { QueueBar } from './QueueBar'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })
const host = { id: 'u1:d1', user_id: 'u1', name: 'Alex' }
const guest = { id: 'u2:d2', user_id: 'u2', name: 'Sam' }

function mount(o: { me: 'host' | 'guest'; rule?: QueueAdds; room?: Partial<Room>; now?: boolean }) {
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const id = String(input).split('/').pop()
    return json({ id, title: `Title ${id}`, year: 2020, files: [], runtime_s: 0, poster_url: null, backdrop_url: null })
  }))
  const send = vi.fn()
  const watchTogether = makeWatchTogether({
    room: makeRoom({ host: 'u1', settings: { ...settings, queue_adds: o.rule ?? 'ask' }, ...o.room }),
    memberId: o.me === 'host' ? host.id : guest.id,
    members: [makeMember(host), makeMember(guest)],
    send,
  })
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <ToastProvider><WatchTogetherContext.Provider value={watchTogether}><QueueBar now={o.now} /></WatchTogetherContext.Provider></ToastProvider>
    </QueryClientProvider>,
  )
  return send
}

test('on the wide page the title that plays comes first, marked Now playing, in place of "Nothing queued."', async () => {
  mount({ me: 'host', now: true })
  expect(await screen.findByText('Title m1')).toBeTruthy()
  expect(screen.getByText('Now playing')).toBeTruthy()
  expect(screen.queryByRole('button', { name: /Title m1/ })).toBeNull()
  expect(screen.queryByText('Nothing queued.')).toBeNull()
  expect(screen.queryByRole('separator')).toBeNull()
})

test('an empty queue says so, and shows no suggestions divider: with no title, or on a page with its own Now Playing card', () => {
  mount({ me: 'host', now: true, room: { item_id: null, file_id: null, phase: 'idle' } })
  expect(screen.getByText('Nothing queued.')).toBeTruthy()
  expect(screen.queryByText('Now playing')).toBeNull()
  expect(screen.queryByRole('separator')).toBeNull()
  cleanup()
  mount({ me: 'host' })
  expect(screen.getByText('Nothing queued.')).toBeTruthy()
  expect(screen.queryByText('Now playing')).toBeNull()
})

test('the first queued title is marked Next, and the host moves, removes and starts titles from a menu', async () => {
  const send = mount({ me: 'host', room: { queue: [{ id: 1, item_id: 'a', added_by: 'u2' }, { id: 2, item_id: 'b', added_by: 'u1' }] } })
  expect(await screen.findByText('Title a')).toBeTruthy()
  expect(screen.getByText('Next')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Title b, queue options' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Move earlier' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'queue_move', id: 2, to: 0 })
  fireEvent.click(screen.getByRole('button', { name: 'Title b, queue options' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'queue_remove', id: 2 })
  fireEvent.click(screen.getByRole('button', { name: 'Title a, queue options' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Play now' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'set_item', item_id: 'a' })
})

test('a member can remove only their own title', async () => {
  const send = mount({ me: 'guest', room: { queue: [{ id: 1, item_id: 'a', added_by: 'u1' }, { id: 2, item_id: 'b', added_by: 'u2' }] } })
  expect(await screen.findByText('Title a')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Title a, queue options' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Title b, queue options' }))
  expect(screen.queryByRole('menuitem', { name: 'Play now' })).toBeNull()
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'queue_remove', id: 2 })
})

test('a suggested card shows its reason, and a click adds it (host), asks (ask) or does nothing (host-only)', async () => {
  const suggested = [{ item_id: 's1', reason: 'next_episode' as const }]
  let send = mount({ me: 'host', room: { suggested } })
  expect(await screen.findByText('Next episode')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Add Title s1 to the queue' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'queue_add', item_id: 's1', at: 'end' })
  cleanup()
  send = mount({ me: 'guest', rule: 'ask', room: { suggested } })
  fireEvent.click(await screen.findByRole('button', { name: 'Ask the host to add Title s1' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'queue_request', item_id: 's1' })
  cleanup()
  send = mount({ me: 'guest', rule: 'host', room: { suggested } })
  expect(await screen.findByText('Title s1')).toBeTruthy()
  expect(screen.queryByRole('button', { name: /Title s1/ })).toBeNull()
})

test('the host answers a request from the Requests menu', async () => {
  const send = mount({ me: 'host', room: { requests: [{ id: 7, item_id: 'r1', by: 'u2' }] } })
  fireEvent.click(screen.getByRole('button', { name: /Requests/ }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Accept' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'request_answer', id: 7, accept: true })
  fireEvent.click(screen.getByRole('button', { name: /Requests/ }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Decline' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'request_answer', id: 7, accept: false })
})

test('a member sees that their request waits for the host, and no Requests menu', () => {
  mount({ me: 'guest', room: { requests: [{ id: 7, item_id: 'r1', by: 'u2' }, { id: 8, item_id: 'r2', by: 'u1' }] } })
  expect(screen.getByText('Waiting for the host · 1')).toBeTruthy()
  expect(screen.queryByRole('button', { name: /Requests/ })).toBeNull()
})
