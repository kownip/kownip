import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, render, renderHook, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import type { ReactNode } from 'react'
import { AuthProvider, useAuth } from '@kow/shared'
import { EventStreamProvider, useStreamLive } from '../events/EventStream'
import { THROTTLE_MS } from '../events/refresh'
import { BACKOFF_MS, type WebSocketLike } from '../watch-together/socket'
import { myRequestsQuery } from '../queries/requests'
import { useJobs } from './api/queries/jobs'
import { PortalMount } from './testMount'
import { adminPath } from './router'
import { acquisitionClient } from '../testAcquisition'

/* The admin pages that the event stream drives: a change refetches them, and they poll only while the socket is down. */

class FakeSocket implements WebSocketLike {
  readyState = 0
  onopen: WebSocketLike['onopen'] = null
  onmessage: WebSocketLike['onmessage'] = null
  onclose: WebSocketLike['onclose'] = null
  onerror: WebSocketLike['onerror'] = null
  closed = false
  constructor(readonly url: string) {}
  send() {
    throw new Error('the client sends nothing on the event stream')
  }
  close() {
    this.closed = true
    this.readyState = 3
  }
  /** The server accepted the socket and sent its first frame. */
  accept() {
    this.readyState = 1
    this.onopen?.()
    this.recv({ t: 'reset', reason: 'connected' })
  }
  recv(frame: unknown) {
    this.onmessage?.({ data: JSON.stringify(frame) })
  }
  drop() {
    this.readyState = 3
    this.onclose?.()
  }
}

let sockets: FakeSocket[]
const createSocket = (url: string) => {
  const socket = new FakeSocket(url)
  sockets.push(socket)
  return socket
}
const lastSocket = () => sockets[sockets.length - 1]!

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const T = '2026-01-01T00:00:00Z'

const ADMIN = { id: 'u1', username: 'admin', display_name: 'Admin', is_admin: true }
const VIEWER = { id: 'u2', username: 'alice', display_name: 'Alice', is_admin: false }

let me: typeof ADMIN
let routes: Record<string, () => unknown>
let fetched: string[]

beforeEach(() => {
  localStorage.clear()
  sockets = []
  fetched = []
  me = ADMIN
  routes = {}
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0] ?? ''
    const key = `${init?.method ?? 'GET'} ${path}`
    fetched.push(key)
    if (key === 'GET /api/v1/auth/me') return json(me)
    const route = routes[key]
    return route ? json(route()) : json({ error: { code: 'not_found', message: 'x' } }, 404)
  }))
  vi.useFakeTimers()
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

const advance = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms) })
const reads = (path: string) => fetched.filter((key) => key === `GET ${path}`).length
const push = (frame: unknown) => act(() => { lastSocket().recv(frame) })

/** The app's query client settings: an answer is fresh for 30 seconds. */
const newClient = () => acquisitionClient({ defaultOptions: { queries: { retry: false, staleTime: 30_000 } } })

function renderPortal(path: string) {
  const client = newClient()
  render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <EventStreamProvider createSocket={createSocket}>
          <MemoryRouter initialEntries={[adminPath(path)]}>
            <PortalMount />
          </MemoryRouter>
        </EventStreamProvider>
      </AuthProvider>
    </QueryClientProvider>,
  )
  return client
}

/** The providers alone, for a hook. */
const streamWrapper = (client: QueryClient) => ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={client}>
    <AuthProvider>
      <EventStreamProvider createSocket={createSocket}>{children}</EventStreamProvider>
    </AuthProvider>
  </QueryClientProvider>
)

/* Jobs */

const JOBS = '/api/v1/jobs'



test('unauthenticated signs out and does not connect again', async () => {
  // A hook, not the portal: after the sign-out the portal shows the sign-in page, which this test does not need.
  routes[`GET ${JOBS}`] = () => ({ items: [] })
  const { result } = renderHook(() => {
    useJobs()
    return useAuth().state.status
  }, { wrapper: streamWrapper(newClient()) })
  await advance(0)
  act(() => lastSocket().accept())
  await advance(0)
  expect(result.current).toBe('signedIn')
  await push({ t: 'error', code: 'unauthenticated' })
  await advance(0)
  expect(result.current).toBe('signedOut')
  expect(lastSocket().closed).toBe(true)
  // Longer than the longest backoff step.
  await advance(2 * BACKOFF_MS[BACKOFF_MS.length - 1]!)
  expect(sockets).toHaveLength(1)
})

/* Downloads */

const QUEUE = '/api/v1/admin/download-queue'
const grab = (id: string, title: string, live: string) => ({
  id, client_id: 'c1', client_name: 'SAB', client_item_id: `nzo_${id}`, protocol: 'usenet', indexer_id: 'i1', release_title: title, guid: id,
  info_hash: null, size: 1_000_000_000, quality: 'webdl-1080p', quality_name: 'WEBDL-1080p', custom_formats: [], languages: [], target: null, state: 'downloading', message: null,
  created_at: T, updated_at: T, can_pause: true, client_error: null,
  live: { status: live, total_bytes: 2_000_000_000, remaining_bytes: 500_000_000, eta_seconds: 3900, message: null, seeding: false, step: null, step_percent: null },
})

async function openDownloadsLive(queue: unknown[]) {
  let items = queue
  routes[`GET ${QUEUE}`] = () => ({ items })
  renderPortal('/download')
  await advance(0)
  act(() => lastSocket().accept())
  await advance(0)
  return (next: unknown[]) => { items = next }
}

test('a download updates in the open Download page after a grab change, with no polling', async () => {
  const serve = await openDownloadsLive([grab('g1', 'First.Release', 'paused')])
  const first = reads(QUEUE)
  expect(screen.getAllByText('First.Release').length).toBeGreaterThan(0)
  await advance(120_000)
  expect(reads(QUEUE)).toBe(first)

  serve([grab('g1', 'First.Release', 'paused'), grab('g2', 'Second.Release', 'paused')])
  await push({ t: 'change', kind: 'grab', ids: ['g2'] })
  await advance(0)
  expect(reads(QUEUE)).toBe(first + 1)
  expect(screen.getAllByText('Second.Release').length).toBeGreaterThan(0)
})

/* A user who is not an administrator */

test('a viewer opens the socket; its reset reads the viewer\'s requests again, and no admin query', async () => {
  me = VIEWER
  routes[`GET ${JOBS}`] = () => ({ items: [] })
  routes['GET /api/v1/requests'] = () => ({ items: [], total: 0 })
  const client = newClient()
  const { result } = renderHook(() => {
    useQuery(myRequestsQuery())
    useJobs()
    return { jobLive: useStreamLive('job'), requestLive: useStreamLive('request') }
  }, { wrapper: streamWrapper(client) })
  await advance(0)
  expect(sockets).toHaveLength(1)
  act(() => lastSocket().accept())
  await advance(0)
  expect(result.current).toEqual({ jobLive: false, requestLive: true })

  // Both answers were read before this socket was asked for: its reset makes only the viewer's requests old.
  act(() => lastSocket().drop())
  await advance(BACKOFF_MS[0]!)
  const jobs = reads(JOBS)
  const requests = reads('/api/v1/requests')
  act(() => lastSocket().accept())
  await push({ t: 'change', kind: 'job', ids: ['j1'] })
  await advance(THROTTLE_MS)
  expect(reads('/api/v1/requests')).toBe(requests + 1)
  expect(reads(JOBS)).toBe(jobs)
  expect(client.getQueryState(['jobs'])?.isInvalidated).toBe(false)
})
