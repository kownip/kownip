import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, render, renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { AuthProvider, installScheme, readStored, saveScheme, serverInfoKeys, writeStored } from '@kow/shared'
import { CARD_SIZE, useCardSize } from '../cardSize'
import type { WebSocketLike } from '../lounge/socket'
import { FakeMoss } from '../preferences/follow/fakeMoss'
import { loadAppearanceDoc } from '../preferences/appearanceDoc'
import { EventStreamProvider } from './EventStream'

/* The settings that follow the user, through the event stream: the stream tells that a key changed, and kow reads it. */

class FakeSocket implements WebSocketLike {
  readyState = 0
  onopen: WebSocketLike['onopen'] = null
  onmessage: WebSocketLike['onmessage'] = null
  onclose: WebSocketLike['onclose'] = null
  onerror: WebSocketLike['onerror'] = null
  constructor(readonly url: string) {}
  send() { throw new Error('the client sends nothing on the event stream') }
  close() { this.readyState = 3 }
  accept() { this.readyState = 1; this.onopen?.(); this.recv({ t: 'reset', reason: 'connected' }) }
  recv(frame: unknown) { this.onmessage?.({ data: JSON.stringify(frame) }) }
}

let moss: FakeMoss
let sockets: FakeSocket[]
const createSocket = (url: string) => { const s = new FakeSocket(url); sockets.push(s); return s }
const socket = () => sockets[sockets.length - 1]!
const push = (frame: unknown) => act(() => { socket().recv(frame) })
const scheme = () => document.documentElement.getAttribute('data-scheme')
const KEYS = ['admin-portal', 'appearance', 'browse', 'recent-searches', 'subtitle-style', 'swipe-actions']

beforeEach(() => {
  localStorage.clear()
  document.documentElement.removeAttribute('data-scheme')
  sockets = []
  moss = new FakeMoss()
  moss.other = (path) => path.endsWith('/auth/me')
    ? new Response(JSON.stringify({ id: 'u1', username: 'alice', display_name: 'Alice', is_admin: false }), { status: 200, headers: { 'Content-Type': 'application/json' } })
    : new Response(JSON.stringify({ error: { code: 'not_found', message: 'x' } }), { status: 404 })
  vi.stubGlobal('fetch', moss.fetch)
  vi.spyOn(console, 'warn').mockImplementation(() => {})
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

const wrapper = (client: QueryClient) => ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={client}>
    <AuthProvider>
      <EventStreamProvider createSocket={createSocket}>{children}</EventStreamProvider>
    </AuthProvider>
  </QueryClientProvider>
)
const newClient = () => new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: 30_000 } } })

/** A device that signs in and whose socket is up. */
async function openDevice() {
  const client = newClient()
  const view = renderHook(() => useCardSize(), { wrapper: wrapper(client) })
  await waitFor(() => expect(sockets).toHaveLength(1))
  act(() => socket().accept())
  await waitFor(() => expect(moss.gets().length).toBeGreaterThanOrEqual(KEYS.length))
  return { client, view }
}

test('the first read at sign-in covers every document, and the socket opening reads none again', async () => {
  await openDevice()
  await act(async () => {})
  expect(moss.gets().map((r) => r.key).sort()).toEqual(KEYS)
})

test('a setting that another device saved shows here after the event, in the page and in the local copy', async () => {
  moss.docs.set('appearance', { version: 1, scheme: 'ocean', cardSize: 'medium' })
  const { view } = await openDevice()
  await waitFor(() => expect(scheme()).toBe('ocean'))
  expect(view.result.current).toBe('medium')
  // The other device saves, and moss tells this one.
  moss.docs.set('appearance', { version: 1, scheme: 'blossom', cardSize: 'x-large' })
  await push({ t: 'change', kind: 'preference', ids: ['appearance'] })
  await waitFor(() => expect(view.result.current).toBe('x-large'))
  expect(scheme()).toBe('blossom')
  expect(localStorage.getItem('kow-scheme')).toBe('blossom')
  expect(localStorage.getItem('kow-card-size')).toBe('x-large')
  // What came from moss is not saved back.
  expect(moss.puts()).toEqual([])
})

test('a key that kow does not follow is not read, and a reset reads all again', async () => {
  await openDevice()
  moss.requests.length = 0
  await push({ t: 'change', kind: 'preference', ids: ['playback', 'item-subtitle-9'] })
  await act(async () => {})
  expect(moss.gets()).toEqual([])
  await push({ t: 'reset', reason: 'overflow' })
  await waitFor(() => expect(moss.gets().map((r) => r.key).sort()).toEqual(KEYS))
})

test('a document that a page reads through a query is read again on the event', async () => {
  const client = newClient()
  const view = renderHook(() => useQuery({ queryKey: ['preferences', 'appearance'], queryFn: loadAppearanceDoc }), { wrapper: wrapper(client) })
  await waitFor(() => expect(sockets).toHaveLength(1))
  act(() => socket().accept())
  await waitFor(() => expect(view.result.current.data).toEqual({ version: 1 }))
  moss.docs.set('appearance', { version: 1, keyboardHelpButton: false })
  await push({ t: 'change', kind: 'preference', ids: ['appearance'] })
  await waitFor(() => expect(view.result.current.data).toEqual({ version: 1, keyboardHelpButton: false }))
})

test('one device saves and another reads it: the setting follows the user', async () => {
  // Device A changes the scheme. moss tells its devices on each save, as the real server does.
  let sendEvent = () => {}
  moss.onSaved = (key) => { sendEvent = () => { void push({ t: 'change', kind: 'preference', ids: [key] }) } }
  const a = await openDevice()
  act(() => saveScheme('canyon'))
  await waitFor(() => expect(moss.docs.get('appearance')).toEqual({ version: 1, scheme: 'canyon' }))
  expect(localStorage.getItem('kow-scheme')).toBe('canyon')
  // moss's echo of the save reads the same document and does not save again.
  sendEvent()
  await waitFor(() => expect(moss.gets('appearance').length).toBeGreaterThanOrEqual(2))
  await act(async () => {})
  expect(moss.puts('appearance')).toHaveLength(1)
  a.view.unmount()
  cleanup()

  // Device B is another browser: nothing is stored there.
  localStorage.clear()
  document.documentElement.removeAttribute('data-scheme')
  sockets = []
  moss.requests.length = 0
  const b = await openDevice()
  await waitFor(() => expect(scheme()).toBe('canyon'))
  expect(readStored(CARD_SIZE)).toBe('medium')
  expect(moss.puts()).toEqual([])
  b.view.unmount()
})

test('there is no flash of the old look: the local value shows at once, before moss answers', async () => {
  localStorage.setItem('kow-scheme', 'violet')
  writeStored(CARD_SIZE, 'large')
  installScheme()
  expect(scheme()).toBe('nebula')
  moss.holdReads()
  moss.docs.set('appearance', { version: 1, scheme: 'ocean', cardSize: 'compact' })
  const client = newClient()
  const view = renderHook(() => useCardSize(), { wrapper: wrapper(client) })
  // The first render and the time moss takes to answer show the local look.
  expect(view.result.current).toBe('large')
  await waitFor(() => expect(sockets).toHaveLength(1))
  await waitFor(() => expect(moss.gets().length).toBeGreaterThan(0))
  expect(view.result.current).toBe('large')
  expect(scheme()).toBe('nebula')
  moss.release()
  await waitFor(() => expect(scheme()).toBe('ocean'))
  expect(view.result.current).toBe('compact')
})

test('a signed-out browser reads nothing', async () => {
  moss.other = () => new Response(JSON.stringify({ error: { code: 'unauthenticated', message: 'x' } }), { status: 401 })
  render(<div />, { wrapper: wrapper(newClient()) })
  await act(async () => {})
  expect(moss.requests).toEqual([])
  expect(sockets).toEqual([])
})

test('when the stream connects again, kow reads what the server says about itself again', async () => {
  const { client } = await openDevice()
  client.setQueryData(serverInfoKeys.all, { acquisition: false })
  push({ t: 'reset', reason: 'overflow' })
  expect(client.getQueryState(serverInfoKeys.all)?.isInvalidated).toBe(false)
  push({ t: 'reset', reason: 'connected' })
  expect(client.getQueryState(serverInfoKeys.all)?.isInvalidated).toBe(true)
})
