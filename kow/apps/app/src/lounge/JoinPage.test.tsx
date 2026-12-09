import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import type { ReactNode } from 'react'
import { JoinPage } from './JoinPage'
import { LoungeBridge } from './LoungeBridge'
import { LoungeContext, type Lounge } from './useLounge'
import { SessionContext, type LoungeSession } from './session'
import { makeLounge, makeRoom } from './testing'

vi.mock('@kow/shared', async (orig) => ({ ...(await orig<object>()), useAuth: () => ({ state: { status: 'signedIn', user: { id: 1 } } }) }))
vi.mock('../search/SearchPages', () => ({ Frame: ({ title, children }: { title: string; children: ReactNode }) => <main><h1>{title}</h1>{children}</main> }))

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const ref = { id: 'm1', title: 'Dune', kind: 'movie' }
const preview = { id: 'r1', name: 'Movie night', host: { id: 'u1', name: 'Alex' }, member_count: 2, item: ref }

function mount(opts: { lounge?: Lounge | null; session?: Partial<LoungeSession>; code?: string } = {}) {
  const session: LoungeSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn(), ...opts.session }
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <SessionContext.Provider value={session}>
        <LoungeContext.Provider value={opts.lounge ?? null}>
          <MemoryRouter initialEntries={[`/lounge/${opts.code ?? 'ABCD-1234'}`]}>
            <Routes><Route path="/lounge/:code" element={<JoinPage />} /><Route path="/" element={<p>Home</p>} /></Routes>
          </MemoryRouter>
        </LoungeContext.Provider>
      </SessionContext.Provider>
    </QueryClientProvider>,
  )
  return session
}

test('shows the room and joins with the code from the link', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => json(preview)))
  const session = mount()
  expect(await screen.findByText('Dune')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Join room' }))
  expect(session.enter).toHaveBeenCalledWith({ id: 'r1', code: 'ABCD-1234' })
})

test('a code that matches no room says so', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => json({ error: { code: 'not_found', message: 'no' } }, 404)))
  mount()
  expect((await screen.findByRole('alert')).textContent).toBe('No room has that code.')
  expect(screen.queryByRole('button', { name: 'Join room' })).toBeNull()
})

test('a refused join shows the reason and ends the try', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => json(preview)))
  const session = mount({ session: { entered: { id: 'r1', code: 'X' } }, lounge: makeLounge({ error: 'full' }) })
  expect((await screen.findByRole('alert')).textContent).toBe('This room is full.')
  expect(session.exit).toHaveBeenCalled()
})

test('a refused join leaves the session once, its text stays when the error clears, and a new try can fail again', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => json(preview)))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const exit = vi.fn()
  const enter = vi.fn()
  const entered = { id: 'r1', code: 'X' }
  // The handlers are new on every render: the page must not answer the same error again.
  const tree = (error: string | null, here: boolean) => (
    <QueryClientProvider client={client}>
      <SessionContext.Provider value={{ entered: here ? entered : null, enter: () => enter(), claim: () => {}, exit: () => exit(), farewell: null, clearFarewell: () => {} }}>
        <LoungeContext.Provider value={here ? makeLounge({ error }) : null}>
          <MemoryRouter initialEntries={['/lounge/X']}><Routes><Route path="/lounge/:code" element={<JoinPage />} /></Routes></MemoryRouter>
        </LoungeContext.Provider>
      </SessionContext.Provider>
    </QueryClientProvider>
  )
  const view = render(tree(null, true))
  await screen.findByText('Dune')
  expect(exit).not.toHaveBeenCalled()
  view.rerender(tree('full', true))
  view.rerender(tree('full', true))
  expect(exit).toHaveBeenCalledTimes(1)
  view.rerender(tree(null, false))
  expect(screen.getByRole('alert').textContent).toBe('This room is full.')
  fireEvent.click(screen.getByRole('button', { name: 'Join room' }))
  expect(enter).toHaveBeenCalledTimes(1)
  expect(screen.queryByRole('alert')).toBeNull()
  view.rerender(tree(null, true))
  view.rerender(tree('full', true))
  view.rerender(tree(null, false))
  expect(screen.getByRole('alert').textContent).toBe('This room is full.')
  expect(exit).toHaveBeenCalledTimes(2)
})

test('pending: the page says it waits for the host', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => json(preview)))
  mount({ session: { entered: { id: 'r1', code: 'X' } }, lounge: makeLounge({ pending: true }) })
  expect(await screen.findByText('Waiting for the host to share this title with you.')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Join room' })).toBeNull()
})

test('once the room welcomes the user the page goes home', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => json(preview)))
  mount({ session: { entered: { id: 'r1', code: 'X' } }, lounge: makeLounge({ room: makeRoom() }) })
  await waitFor(() => expect(screen.getByText('Home')).toBeTruthy())
})

test('no floating resume card: a room the page has not entered shows no toast', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => json({ id: 'r1', code: 'C', name: 'Movie night', item: ref })))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const session: LoungeSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(<QueryClientProvider client={client}><SessionContext.Provider value={session}><LoungeBridge /></SessionContext.Provider></QueryClientProvider>)
  await new Promise((r) => setTimeout(r, 20))
  expect(screen.queryByRole('region', { name: 'Resume Lounge Room' })).toBeNull()
})
