import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { AppRoutes } from './App'

const admin = { id: 'u1', username: 'ada', display_name: 'Ada Lovelace', is_admin: true }
const viewer = { id: 'u2', username: 'bo', display_name: 'Bo', is_admin: false }

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })

/** moss as a table of `METHOD path` to responses. */
function moss(routes: Record<string, () => Response>) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const make = routes[`${init?.method ?? 'GET'} ${url}`]
      return make ? make() : json(200, { items: [] }) // an empty list is what moss answers for rows and shortcuts
    }),
  )
}

function renderAt(path: string, client = new QueryClient({ defaultOptions: { queries: { retry: false } } })) {
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[path]}>
          <AppRoutes />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test('Home accepts libraries cached by the admin portal', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, admin) })
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  client.setQueryData(['libraries'], { items: [] })
  renderAt('/', client)
  expect(await screen.findByRole('button', { name: 'Account menu' })).toBeInTheDocument()
})

beforeEach(() => localStorage.clear())
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

test('a signed-out visit lands on the sign-in page', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(401, { error: { code: 'unauthenticated', message: 'no session' } }) })
  renderAt('/')
  expect(await screen.findByRole('heading', { name: 'Sign in' })).toBeInTheDocument()
})

test.each(['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'])('%s starts keyboard navigation on a search page', async (key) => {
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  renderAt('/search/online')
  const search = await screen.findByRole('searchbox', { name: 'Search online' })
  fireEvent.keyDown(document.body, { key })
  expect(document.activeElement).not.toBe(document.body)
  expect(document.activeElement).toBeInstanceOf(HTMLElement)
  expect(search).toBeInTheDocument()
})

const openAccount = async () => fireEvent.click(await screen.findByRole('button', { name: 'Account menu' }))

test('a regular user reaches Home and gets no link to the admin app', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  renderAt('/')
  await openAccount()
  expect(await screen.findByText('Bo')).toBeInTheDocument()
  expect(screen.queryByRole('menuitem', { name: 'Administration' })).not.toBeInTheDocument()
})

test('an admin reaches Home with a link to the admin app', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, admin) })
  renderAt('/')
  await openAccount()
  expect(await screen.findByRole('menuitem', { name: 'Administration' })).toBeInTheDocument()
})

test('signing out returns to the sign-in page', async () => {
  moss({
    'GET /api/v1/auth/me': () => json(200, viewer),
    'POST /api/v1/auth/logout': () => new Response(null, { status: 204 }),
  })
  renderAt('/')
  await openAccount()
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Sign out' }))
  await waitFor(() => expect(screen.getByRole('heading', { name: 'Sign in' })).toBeInTheDocument())
})
