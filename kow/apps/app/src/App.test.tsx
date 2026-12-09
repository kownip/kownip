import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { AppRoutes } from './App'
import { loungeEnabled, setLoungeEnabled } from './lounge/enabled'
import { seriesFixtureAnswer } from './title/seriesFixture'

const admin = { id: 'u1', username: 'ada', display_name: 'Ada Lovelace', is_admin: true }
const viewer = { id: 'u2', username: 'bo', display_name: 'Bo', is_admin: false }

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })

/** moss as a table of `METHOD path` to responses. */
function moss(routes: Record<string, () => Response>) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const make = routes[`${init?.method ?? 'GET'} ${url}`]
      return make ? make() : seriesFixtureAnswer(url) ?? json(200, { items: [] }) // an empty list is what moss answers for rows and shortcuts
    }),
  )
}

function renderAt(path: string | { pathname: string; state: unknown }, client = new QueryClient({ defaultOptions: { queries: { retry: false } } })) {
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

test('the account menu shows direct shortcuts during G navigation and when opened normally', async () => {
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
  expect(within(menu).getByRole('menuitem', { name: 'Browse' }).querySelector('kbd')).toHaveTextContent('L')
  expect(within(menu).getByRole('menuitem', { name: 'Preferences' }).querySelector('kbd')).toHaveTextContent(',')
  expect(within(menu).getByRole('menuitem', { name: 'System' }).querySelector('kbd')).toHaveTextContent('.')
  expect(menu).not.toHaveTextContent('then')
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

test('the series hero folds to the title and facts while keeping the selected season', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: false, addEventListener() {}, removeEventListener() {} })))
  renderAt('/title/t1')
  const collapse = await screen.findByRole('button', { name: 'Collapse hero' })
  expect(collapse.closest('.hero-actions')).toBeInTheDocument()
  const season = screen.getByRole('button', { name: /^Season 3\b/ })
  fireEvent.click(season)
  collapse.focus()
  fireEvent.click(collapse)

  const expand = screen.getByRole('button', { name: 'Expand hero' })
  const summary = screen.getByRole('heading', { name: 'Ashfall Tapes' }).closest('header')!
  expect(within(summary).getByText('2024')).toBeInTheDocument()
  expect(within(summary).getByText('3 seasons')).toBeInTheDocument()
  expect(summary.closest('.td')).toHaveAttribute('data-hero-collapsed')
  expect(document.querySelector('.td-snap')).not.toBeInTheDocument()
  expect(document.querySelector('.hero-actions')).not.toBeInTheDocument()
  expect(expand).toHaveAttribute('aria-expanded', 'false')
  expect(expand).toHaveFocus()
  expect(season).toHaveAttribute('aria-pressed', 'true')

  fireEvent.click(expand)
  const restored = screen.getByRole('button', { name: 'Collapse hero' })
  expect(restored).toHaveAttribute('aria-expanded', 'true')
  expect(restored).toHaveFocus()
  expect(document.querySelector('.td-snap')).toBeInTheDocument()
  expect(document.querySelector('.hero-actions')).toBeInTheDocument()
  expect(season).toHaveAttribute('aria-pressed', 'true')
  fireEvent.keyDown(restored, { key: 'Escape' })
  expect(screen.getByTestId('location')).toHaveTextContent(/^\/$/)
})

test('opening a series from the library starts with the compact hero and episodes', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  vi.stubGlobal('scrollTo', vi.fn())
  renderAt({ pathname: '/title/t1', state: { collapseHero: true } })

  expect(await screen.findByRole('button', { name: 'Expand hero' })).toHaveAttribute('aria-expanded', 'false')
  expect(screen.getByRole('region', { name: 'Episodes' })).toBeInTheDocument()
  expect(document.querySelector('.td-snap')).not.toBeInTheDocument()
  expect(window.scrollTo).toHaveBeenCalledWith(0, 0)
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
  expect(await screen.findByRole('heading', { name: /^Sign in to/ })).toBeInTheDocument()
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
  expect(within(await screen.findByRole('menu')).getByText('Bo')).toBeInTheDocument()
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
  await waitFor(() => expect(screen.getByRole('heading', { name: /^Sign in to/ })).toBeInTheDocument())
})

/** The saved Home copies of two users of this server, one of another server, and a search of the person who leaves. */
const savedCopies = () => {
  const doc = JSON.stringify({ v: 1, at: Date.now(), fixed: {}, shelves: [], deferred: {} })
  for (const key of [`${location.origin}:u2`, `${location.origin}:u7`, 'https://other.test:u2']) localStorage.setItem(`kow.home.copy:${key}`, doc)
  localStorage.setItem('kow.recentSearches', JSON.stringify(['dune']))
}
const left = () => ({ copies: Object.keys(localStorage).filter((k) => k.startsWith('kow.home.copy:')), searches: localStorage.getItem('kow.recentSearches') })

test('signing out removes every saved Home copy of this server and the recent searches, and no other server\'s copy', async () => {
  savedCopies()
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer), 'POST /api/v1/auth/logout': () => new Response(null, { status: 204 }) })
  renderAt('/')
  await openAccount()
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Sign out' }))
  await waitFor(() => expect(screen.getByRole('heading', { name: /^Sign in to/ })).toBeInTheDocument())
  expect(left()).toEqual({ copies: ['kow.home.copy:https://other.test:u2'], searches: null })
})

test('moss answering 401 to a live session removes them the same way', async () => {
  savedCopies()
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    if (url.endsWith('/api/v1/auth/me')) return json(200, viewer)
    if (url.includes('/api/v1/continue-watching')) return json(401, { error: { code: 'unauthenticated', message: 'session ended' } })
    return seriesFixtureAnswer(url) ?? json(200, { items: [] })
  }))
  renderAt('/')
  await waitFor(() => expect(screen.getByRole('heading', { name: /^Sign in to/ })).toBeInTheDocument())
  expect(left()).toEqual({ copies: ['kow.home.copy:https://other.test:u2'], searches: null })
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

/* ---- Lounge Rooms on and off (lounge/enabled.ts) ---- */

test('the desktop header has the Lounge button while Lounge Rooms is on', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  renderAt('/')
  expect(await screen.findByRole('button', { name: 'Lounge Rooms' })).toBeInTheDocument()
})

test('with Lounge Rooms off the desktop header has no Lounge button, and moss is not asked about rooms', async () => {
  setLoungeEnabled(viewer.id, false)
  moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  renderAt('/')
  expect(await screen.findByRole('button', { name: 'Account menu' })).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: /^Lounge Room/ })).toBeNull()
  expect(vi.mocked(fetch).mock.calls.some(([url]) => String(url).includes('/lounges'))).toBe(false)
})

test('with Lounge Rooms off a join link shows a notice; turning it on shows the room', async () => {
  setLoungeEnabled(viewer.id, false)
  moss({
    'GET /api/v1/auth/me': () => json(200, viewer),
    'GET /api/v1/lounges/by-code/ABC': () => json(200, { id: 'r1', name: 'Movie night', host: { id: 'u1', name: 'Ada' }, member_count: 1 }),
  })
  renderAt('/lounge/ABC')
  expect(await screen.findByRole('heading', { name: 'Lounge Rooms is off' })).toBeInTheDocument()
  expect(screen.getByTestId('location').textContent).toBe('/lounge/ABC')
  fireEvent.click(screen.getByRole('button', { name: 'Turn on Lounge Rooms' }))
  expect(await screen.findByRole('heading', { name: 'Join a Lounge Room' })).toBeInTheDocument()
  expect(loungeEnabled(viewer.id)).toBe(true)
})
