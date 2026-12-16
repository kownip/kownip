import { useEffect } from 'react'
import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { WATCH_TOGETHER_KEYS } from '../queries/watchTogether'
import { WatchTogetherRoot, useWatchTogetherSession, type WatchTogetherSession } from './session'
import { makeWatchTogether } from './testing'
import { WatchTogetherContext, type WatchTogether } from './useWatchTogether'

const auth = vi.hoisted(() => ({ state: { status: 'signedIn', user: { id: 1 } } as unknown }))
const provider = vi.hoisted(() => ({ url: null as string | null, urls: [] as (string | null)[], onUnauthenticated: undefined as undefined | (() => void) }))
vi.mock('@kow/shared', async (orig) => ({ ...(await orig<object>()), useAuth: () => ({ state: auth.state }) }))
vi.mock('./WatchTogetherProvider', () => ({
  WatchTogetherProvider: (p: { url: string | null; onUnauthenticated?: () => void; children: React.ReactNode }) => {
    provider.url = p.url
    if (provider.urls.at(-1) !== p.url) provider.urls.push(p.url)
    provider.onUnauthenticated = p.onUnauthenticated
    return <>{p.children}</>
  },
}))

const seen = { session: null as WatchTogetherSession | null }
const Probe = () => { const s = useWatchTogetherSession(); useEffect(() => { seen.session = s }); return null }
const session = new Proxy({} as WatchTogetherSession, { get: (_, k) => (seen.session as unknown as Record<string, unknown>)[k as string] })
const client = new QueryClient()
const tree = () => <QueryClientProvider client={client}><WatchTogetherRoot><Probe /></WatchTogetherRoot></QueryClientProvider>
const signedIn = (id: number) => ({ status: 'signedIn', user: { id } })

afterEach(() => { cleanup(); auth.state = signedIn(1); provider.url = null; provider.urls = []; client.clear() })

test('a room does not outlive its user: sign-out and another sign-in leave no room, socket or cached room', () => {
  auth.state = signedIn(1)
  const view = render(tree())
  act(() => session.enter({ id: 'r1' }))
  expect(provider.url).toContain('/watch-together/rooms/r1/ws')
  client.setQueryData(WATCH_TOGETHER_KEYS.current, { id: 'r1' })
  client.setQueryData(WATCH_TOGETHER_KEYS.list, { items: [] })

  auth.state = { status: 'signedOut' }
  view.rerender(tree())
  expect(session.entered).toBeNull()
  expect(provider.url).toBeNull()

  auth.state = signedIn(2)
  view.rerender(tree())
  expect(session.entered).toBeNull()
  expect(provider.url).toBeNull()
  expect(client.getQueryData(WATCH_TOGETHER_KEYS.current)).toBeUndefined()
  expect(client.getQueryData(WATCH_TOGETHER_KEYS.list)).toBeUndefined()
})

test('an unauthenticated error from the socket leaves the room without a farewell', () => {
  render(tree())
  act(() => session.enter({ id: 'r1' }))
  act(() => provider.onUnauthenticated?.())
  expect(session.entered).toBeNull()
  expect(session.farewell).toBeNull()
})

// A member of a room is in it: no "Resume" step.
const member = (room: { id: string } | null) => vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
  const path = String(input).replace(/^.*\/api\/v1/, '')
  if (path === '/watch-together/rooms/current' && room) return new Response(JSON.stringify({ code: 'C', name: 'weebers', item: null, ...room }), { status: 200 })
  return new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })
}))

test('a room that closes says its farewell once and ends the session', async () => {
  member(null)
  const asked = () => vi.mocked(fetch).mock.calls.filter(([url]) => String(url).endsWith('/watch-together/rooms/current')).length
  const room = (value: WatchTogether) => <WatchTogetherContext.Provider value={value}>{tree()}</WatchTogetherContext.Provider>
  const view = render(room(makeWatchTogether()))
  act(() => session.enter({ id: 'r1' }))
  const closed = { kind: 'ended', reason: 'host_ended' } as const
  view.rerender(room(makeWatchTogether({ closed })))
  expect(session.farewell).toBe('The room ended.')
  expect(session.entered).toBeNull()
  await waitFor(() => expect(asked()).toBeGreaterThan(0))
  act(() => session.clearFarewell())
  view.rerender(room(makeWatchTogether({ closed })))
  view.rerender(room(makeWatchTogether({ closed })))
  expect(session.farewell).toBeNull()
  view.rerender(room(makeWatchTogether({ closed: { kind: 'removed', reason: 'kicked' } })))
  expect(session.farewell).toBe('You were removed from the room.')
  vi.unstubAllGlobals()
})
