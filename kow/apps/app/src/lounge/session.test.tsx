import { StrictMode, useEffect } from 'react'
import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { LOUNGE_KEYS } from '../queries/lounges'
import { LoungeRoot, useLoungeSession, type LoungeSession } from './session'
import { makeLounge } from './testing'
import { LoungeContext, type Lounge } from './useLounge'

const auth = vi.hoisted(() => ({ state: { status: 'signedIn', user: { id: 1 } } as unknown }))
const provider = vi.hoisted(() => ({ url: null as string | null, urls: [] as (string | null)[], onUnauthenticated: undefined as undefined | (() => void) }))
vi.mock('@kow/shared', async (orig) => ({ ...(await orig<object>()), useAuth: () => ({ state: auth.state }) }))
vi.mock('./LoungeProvider', () => ({
  LoungeProvider: (p: { url: string | null; onUnauthenticated?: () => void; children: React.ReactNode }) => {
    provider.url = p.url
    if (provider.urls.at(-1) !== p.url) provider.urls.push(p.url)
    provider.onUnauthenticated = p.onUnauthenticated
    return <>{p.children}</>
  },
}))

const seen = { session: null as LoungeSession | null }
const Probe = () => { const s = useLoungeSession(); useEffect(() => { seen.session = s }); return null }
const session = new Proxy({} as LoungeSession, { get: (_, k) => (seen.session as unknown as Record<string, unknown>)[k as string] })
const client = new QueryClient()
const tree = () => <QueryClientProvider client={client}><LoungeRoot><Probe /></LoungeRoot></QueryClientProvider>
const signedIn = (id: number) => ({ status: 'signedIn', user: { id } })

afterEach(() => { cleanup(); auth.state = signedIn(1); provider.url = null; provider.urls = []; client.clear() })

test('a room does not outlive its user: sign-out and another sign-in leave no room, socket or cached room', () => {
  auth.state = signedIn(1)
  const view = render(tree())
  act(() => session.enter({ id: 'r1' }))
  expect(provider.url).toContain('/lounges/r1/ws')
  client.setQueryData(LOUNGE_KEYS.current, { id: 'r1' })
  client.setQueryData(LOUNGE_KEYS.list, { items: [] })

  auth.state = { status: 'signedOut' }
  view.rerender(tree())
  expect(session.entered).toBeNull()
  expect(provider.url).toBeNull()

  auth.state = signedIn(2)
  view.rerender(tree())
  expect(session.entered).toBeNull()
  expect(provider.url).toBeNull()
  expect(client.getQueryData(LOUNGE_KEYS.current)).toBeUndefined()
  expect(client.getQueryData(LOUNGE_KEYS.list)).toBeUndefined()
})

test('a switch straight to another user (no sign-out page between) also leaves the room', () => {
  const view = render(tree())
  act(() => session.enter({ id: 'r1' }))
  auth.state = signedIn(2)
  view.rerender(tree())
  expect(provider.url).toBeNull()
})

test('the same user keeps the room across renders', () => {
  const view = render(tree())
  act(() => session.enter({ id: 'r1' }))
  view.rerender(tree())
  expect(provider.url).toContain('/lounges/r1/ws')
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
  if (path === '/lounges/current' && room) return new Response(JSON.stringify({ code: 'C', name: 'weebers', item: null, ...room }), { status: 200 })
  return new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })
}))

test('a member enters their room by itself on load, as not watching', async () => {
  member({ id: 'r1' })
  render(tree())
  await waitFor(() => expect(session.entered).toEqual({ id: 'r1', auto: true }))
  expect(provider.url).toContain('/lounges/r1/ws')
  vi.unstubAllGlobals()
})

test('no room when moss says the user is in none', async () => {
  member(null)
  render(tree())
  await new Promise((r) => setTimeout(r, 30))
  expect(session.entered).toBeNull()
  vi.unstubAllGlobals()
})

test('after Leave the page does not enter the same room again by itself; a new room is entered', async () => {
  member({ id: 'r1' })
  render(tree())
  await waitFor(() => expect(session.entered?.id).toBe('r1'))
  act(() => session.exit())
  expect(session.entered).toBeNull()
  // A stale answer (moss has not seen the leave yet) still names r1: it is not entered again.
  act(() => client.setQueryData(LOUNGE_KEYS.current, { id: 'r1', code: 'C', name: 'weebers', item: null }))
  await new Promise((r) => setTimeout(r, 30))
  expect(session.entered).toBeNull()
  act(() => client.setQueryData(LOUNGE_KEYS.current, { id: 'r2', code: 'D', name: 'other', item: null }))
  await waitFor(() => expect(session.entered).toEqual({ id: 'r2', auto: true }))
  vi.unstubAllGlobals()
})

test('signed out, nothing is asked and nothing is entered', async () => {
  auth.state = { status: 'signedOut' }
  member({ id: 'r1' })
  render(tree())
  await new Promise((r) => setTimeout(r, 30))
  expect(session.entered ?? null).toBeNull()
  expect(fetch).not.toHaveBeenCalled()
  vi.unstubAllGlobals()
})

test("another user never enters the room that the last user's cached answer names", async () => {
  member(null)
  const view = render(tree())
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  act(() => session.exit())
  auth.state = signedIn(2)
  client.setQueryData(LOUNGE_KEYS.current, { id: 'r1', code: 'C', name: 'weebers', item: null })
  view.rerender(tree())
  await new Promise((r) => setTimeout(r, 30))
  expect(session.entered).toBeNull()
  expect(provider.urls).toEqual([null])
  vi.unstubAllGlobals()
})

test('strict mode: the room is entered once and its socket address stays', async () => {
  member({ id: 'r1' })
  const view = render(<StrictMode>{tree()}</StrictMode>)
  await waitFor(() => expect(session.entered).toEqual({ id: 'r1', auto: true }))
  view.rerender(<StrictMode>{tree()}</StrictMode>)
  await new Promise((r) => setTimeout(r, 30))
  expect(provider.urls).toEqual([null, expect.stringContaining('/lounges/r1/ws')])
  vi.unstubAllGlobals()
})

test('a room that closes says its farewell once and ends the session', async () => {
  member(null)
  const asked = () => vi.mocked(fetch).mock.calls.filter(([url]) => String(url).endsWith('/lounges/current')).length
  const room = (value: Lounge) => <LoungeContext.Provider value={value}>{tree()}</LoungeContext.Provider>
  const view = render(room(makeLounge()))
  act(() => session.enter({ id: 'r1' }))
  const closed = { kind: 'ended', reason: 'host_ended' } as const
  view.rerender(room(makeLounge({ closed })))
  expect(session.farewell).toBe('The room ended.')
  expect(session.entered).toBeNull()
  await waitFor(() => expect(asked()).toBeGreaterThan(0))
  act(() => session.clearFarewell())
  view.rerender(room(makeLounge({ closed })))
  view.rerender(room(makeLounge({ closed })))
  expect(session.farewell).toBeNull()
  view.rerender(room(makeLounge({ closed: { kind: 'removed', reason: 'kicked' } })))
  expect(session.farewell).toBe('You were removed from the room.')
  vi.unstubAllGlobals()
})
