import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router'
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
          <Location />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

function Location() {
  const { pathname } = useLocation()
  return <output data-testid="location">{pathname}</output>
}

test.each([admin, viewer])('comma opens preferences for $username but does not interrupt typing', async (user) => {
  moss({ 'GET /api/v1/auth/me': () => json(200, user) })
  renderAt('/search')
  const search = await screen.findByRole('searchbox', { name: 'Search' })
  fireEvent.keyDown(search, { key: ',' })
  expect(screen.getByTestId('location')).toHaveTextContent('/search')
  fireEvent.keyDown(document.body, { key: ',' })
  expect(screen.getByTestId('location')).toHaveTextContent('/preferences')
})

test.each([{ user: admin, destination: '/admin/dashboard' }, { user: viewer, destination: '/search' }])(
  'period is reserved for admins ($user.username)', async ({ user, destination }) => {
    moss({ 'GET /api/v1/auth/me': () => json(200, user) })
    renderAt('/search')
    await screen.findByRole('searchbox', { name: 'Search' })
    fireEvent.keyDown(document.body, { key: '.' })
    expect(screen.getByTestId('location')).toHaveTextContent(destination)
  },
)

test('the account menu shows only destination letters during G navigation and full shortcuts when opened normally', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, admin) })
  renderAt('/search')
  await screen.findByRole('searchbox', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: 'g' })
  let menu = await screen.findByRole('menu', { name: 'Account' })
  expect(within(menu).getByRole('menuitem', { name: 'Preferences' }).querySelector('kbd')).toHaveTextContent(',')
  expect(within(menu).getByRole('menuitem', { name: 'System' }).querySelector('kbd')).toHaveTextContent('.')
  expect(menu).not.toHaveTextContent('then')
  expect(menu).not.toHaveTextContent('Alt')
  fireEvent.keyDown(document.body, { key: 'Escape' })
  fireEvent.click(screen.getByRole('button', { name: 'Account menu' }))
  menu = await screen.findByRole('menu', { name: 'Account' })
  expect(menu).toHaveTextContent('G then ,')
  expect(menu).toHaveTextContent('G then .')
})

test.each([
  { key: 'h', destination: '/' },
  { key: 'l', destination: '/library' },
  { key: ',', destination: '/preferences' },
  { key: '.', destination: '/admin/dashboard' },
])('G then $key opens $destination for an admin', async ({ key, destination }) => {
  moss({ 'GET /api/v1/auth/me': () => json(200, admin) })
  renderAt('/search')
  await screen.findByRole('searchbox', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: 'g' })
  expect(await screen.findByRole('menu', { name: 'Account' })).toBeInTheDocument()
  expect(document.documentElement).toHaveAttribute('data-go-hints')
  fireEvent.keyDown(document.body, { key })
  expect(screen.getByTestId('location')).toHaveTextContent(destination)
  expect(document.documentElement).not.toHaveAttribute('data-go-hints')
})

test('G navigation respects typing, cancellation and admin access', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  renderAt('/search')
  const search = await screen.findByRole('searchbox', { name: 'Search' })
  fireEvent.keyDown(search, { key: 'g' })
  expect(document.documentElement).not.toHaveAttribute('data-go-hints')
  fireEvent.keyDown(document.body, { key: 'g' })
  fireEvent.keyDown(document.body, { key: '.' })
  expect(screen.getByTestId('location')).toHaveTextContent('/search')
  fireEvent.keyDown(document.body, { key: 'g' })
  fireEvent.keyDown(document.body, { key: 'Escape' })
  fireEvent.keyDown(document.body, { key: 'h' })
  expect(screen.getByTestId('location')).toHaveTextContent('/search')
  expect(document.documentElement).not.toHaveAttribute('data-go-hints')
})

test('Escape in the app shell follows Back to Home', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  renderAt('/search')
  await screen.findByRole('searchbox', { name: 'Search' })
  expect(document.querySelector('.side-rail a[aria-label="Back to Home"]')).toBeInTheDocument()
  fireEvent.keyDown(document.body, { key: 'Escape' })
  expect(screen.getByTestId('location')).toHaveTextContent('/')
})

test('G numbers the visible side rail and selects its destination', async () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  renderAt('/search')
  await screen.findByRole('searchbox', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: 'g' })
  const rail = document.querySelector<HTMLElement>('.side-rail')!
  expect(within(rail).getByRole('link', { name: 'Back to Home' }).querySelector('.side-rail-go-hint')).toHaveTextContent('1')
  fireEvent.keyDown(document.body, { key: '1' })
  await waitFor(() => expect(screen.getByTestId('location')).toHaveTextContent('/'))
  vi.restoreAllMocks()
})

test('G then 3 navigates to the third rail item while the account menu is open', async () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  moss({ 'GET /api/v1/auth/me': () => json(200, admin) })
  renderAt('/search')
  await screen.findByRole('searchbox', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: 'g' })
  expect(await screen.findByRole('menu', { name: 'Account' })).toBeInTheDocument()
  fireEvent.keyDown(document.body, { key: '3' })
  await waitFor(() => expect(screen.getByTestId('location')).toHaveTextContent('/library'))
  vi.restoreAllMocks()
})

test.each(['/search', '/preferences', '/admin/logs'])('G numbers every visible rail item in %s', async (path) => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  moss({ 'GET /api/v1/auth/me': () => json(200, admin) })
  renderAt(path)
  await screen.findByRole('button', { name: 'Account menu' })
  await waitFor(() => expect(document.querySelector('.side-rail-list a')).toBeInTheDocument())
  fireEvent.keyDown(document.body, { key: 'g' })
  const links = document.querySelectorAll<HTMLAnchorElement>('.side-rail-list > li.exit > a, .side-rail-list > li > a[data-to]')
  expect(links.length).toBeGreaterThan(1)
  Array.from(links).slice(0, 9).forEach((link, index) => {
    expect(link.querySelector('.side-rail-go-hint')).toHaveTextContent(String(index + 1))
  })
  fireEvent.keyDown(document.body, { key: 'Escape' })
  expect(document.documentElement).not.toHaveAttribute('data-go-hints')
  vi.restoreAllMocks()
})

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
  renderAt('/search')
  const search = await screen.findByRole('searchbox', { name: 'Search' })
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
  expect(screen.queryByRole('menuitem', { name: 'System' })).not.toBeInTheDocument()
})

test('an admin reaches Home with a System item', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, admin) })
  renderAt('/')
  await openAccount()
  expect(await screen.findByRole('menuitem', { name: 'System' })).toBeInTheDocument()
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


test('L opens Library from Home without interrupting typing', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  renderAt('/')
  await screen.findByRole('navigation', { name: 'Main' })
  const input = document.createElement('input')
  document.body.appendChild(input)
  input.focus()
  fireEvent.keyDown(input, { key: 'l' })
  expect(screen.getByTestId('location').textContent).toBe('/')
  input.remove()
  fireEvent.keyDown(document.body, { key: 'l' })
  await waitFor(() => expect(screen.getByTestId('location').textContent).toBe('/library'))
})
