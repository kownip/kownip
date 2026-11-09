import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { PortalMount } from '../testMount'
import { AuthProvider, loginError, safeNext, ApiError } from '@kow/shared'
import { setupProblem } from './Setup'

const admin = { id: 'u1', username: 'ada', display_name: 'Ada Lovelace', is_admin: true }
const viewer = { id: 'u2', username: 'bo', display_name: 'Bo', is_admin: false }

const json = (status: number, body: unknown, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), { status, headers })
const unauthenticated = () => json(401, { error: { code: 'unauthenticated', message: 'no session' } })

/** moss as a table of `METHOD path` to responses; anything else answers an empty list. */
function moss(routes: Record<string, () => Response>) {
  const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
    const make = routes[`${init?.method ?? 'GET'} ${url}`]
    return make ? make() : json(200, { items: [], dropped: 0 })
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

function renderAt(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[path]}>
          <PortalMount />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

beforeEach(() => localStorage.clear())
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

test('safeNext keeps in-app paths and sends everything else home', () => {
  expect(safeNext('/jobs?x=1', '/dashboard')).toBe('/jobs?x=1')
  expect(safeNext(null, '/dashboard')).toBe('/dashboard')
  expect(safeNext('//evil.example', '/dashboard')).toBe('/dashboard')
  expect(safeNext('https://evil.example', '/dashboard')).toBe('/dashboard')
  expect(safeNext('/login', '/dashboard')).toBe('/dashboard')
})

test('loginError never says which part was wrong and reads Retry-After', () => {
  expect(loginError(new ApiError(401, 'invalid_credentials', 'x'))).toBe('Wrong username or password.')
  expect(loginError(new ApiError(429, 'too_many_attempts', 'x', undefined, 30))).toContain('30 seconds')
  expect(loginError(new TypeError('network'))).toContain('server is reachable')
})

test('a signed-out visit to a page lands on the login page', async () => {
  moss({ 'GET /api/v1/auth/me': unauthenticated })
  renderAt('/admin/jobs')
  expect(await screen.findByRole('heading', { name: 'Sign in' })).toBeInTheDocument()
})

const schedulerRoutes = ['/admin/queue', '/admin/tasks/t1'] as const

function expectNoSchedulerRequests(fetchMock: ReturnType<typeof moss>) {
  const calls = fetchMock.mock.calls
  expect(calls.some(([url]) => String(url).startsWith('/api/v1/admin/queue'))).toBe(false)
  expect(calls.some(([url]) => String(url).startsWith('/api/v1/tasks/'))).toBe(false)
  expect(calls.some(([, init]) => init?.method === 'POST')).toBe(false)
}

test.each(schedulerRoutes)('signed-out visitors cannot load scheduler route %s', async path => {
  const fetchMock = moss({ 'GET /api/v1/auth/me': unauthenticated })
  renderAt(path)
  expect(await screen.findByRole('heading', { name: 'Sign in' })).toBeInTheDocument()
  expectNoSchedulerRequests(fetchMock)
})

test.each(schedulerRoutes)('viewers cannot load scheduler route %s', async path => {
  const fetchMock = moss({ 'GET /api/v1/auth/me': () => json(200, viewer) })
  renderAt(path)
  expect(await screen.findByRole('heading', { name: 'Admins only' })).toBeInTheDocument()
  expectNoSchedulerRequests(fetchMock)
})

test('signing in opens the page that was asked for', async () => {
  const fetchMock = moss({
    'GET /api/v1/auth/me': unauthenticated,
    'POST /api/v1/auth/login': () => json(200, { token: 't', expires_at: '2030-01-01T00:00:00Z', user: admin }),
  })
  renderAt('/login?next=%2Fadmin%2Fjobs')
  fireEvent.change(await screen.findByLabelText('Username'), { target: { value: ' ada ' } })
  fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'hunter2hunter2' } })
  fireEvent.click(screen.getByRole('button', { name: 'Sign in' }))
  expect(await screen.findByRole('heading', { name: 'Jobs' })).toBeInTheDocument()
  const login = fetchMock.mock.calls.find(([url]) => url === '/api/v1/auth/login')
  expect(JSON.parse(String(login?.[1]?.body))).toEqual({ username: 'ada', password: 'hunter2hunter2' })
})

test('a wrong password shows one line and clears the password', async () => {
  moss({
    'GET /api/v1/auth/me': unauthenticated,
    'POST /api/v1/auth/login': () => json(401, { error: { code: 'invalid_credentials', message: 'nope' } }),
  })
  renderAt('/login')
  fireEvent.change(await screen.findByLabelText('Username'), { target: { value: 'ada' } })
  fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'wrong' } })
  fireEvent.click(screen.getByRole('button', { name: 'Sign in' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Wrong username or password.')
  expect(screen.getByLabelText('Password')).toHaveValue('')
})

test('a rate-limited sign-in says how long to wait', async () => {
  moss({
    'GET /api/v1/auth/me': unauthenticated,
    'POST /api/v1/auth/login': () => json(429, { error: { code: 'too_many_attempts', message: 'slow' } }, { 'Retry-After': '45' }),
  })
  renderAt('/login')
  fireEvent.change(await screen.findByLabelText('Username'), { target: { value: 'ada' } })
  fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'x' } })
  fireEvent.click(screen.getByRole('button', { name: 'Sign in' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('45 seconds')
})

test('a signed-in viewer gets the admins-only screen and can sign out', async () => {
  const fetchMock = moss({
    'GET /api/v1/auth/me': () => json(200, viewer),
    'POST /api/v1/auth/logout': () => new Response(null, { status: 204 }),
  })
  renderAt('/admin/dashboard')
  expect(await screen.findByRole('heading', { name: 'Admins only' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Sign out' }))
  expect(await screen.findByRole('heading', { name: 'Sign in' })).toBeInTheDocument()
  await waitFor(() => expect(fetchMock).toHaveBeenCalledWith('/api/v1/auth/logout', expect.objectContaining({ method: 'POST' })))
})

test('an admin reaches the app and the header shows who is signed in', async () => {
  moss({ 'GET /api/v1/auth/me': () => json(200, admin) })
  renderAt('/admin/dashboard')
  expect(await screen.findByRole('button', { name: 'Account menu' })).toHaveTextContent('AL')
})

test('a session that ends mid-use drops back to the login page', async () => {
  let me = 0
  moss({
    'GET /api/v1/auth/me': () => (me++ === 0 ? json(200, admin) : unauthenticated()),
    'GET /api/v1/jobs': unauthenticated,
  })
  renderAt('/admin/jobs')
  expect(await screen.findByRole('heading', { name: 'Sign in' })).toBeInTheDocument()
})

const setupNeeded = () => json(200, { needs_setup: true })
const fillSetup = async (over: Partial<Record<string, string>> = {}) => {
  const v = { 'Setup code': 'abc123', Username: 'ada', 'Display name': 'Ada Lovelace', Password: 'correct horse battery', 'Confirm password': 'correct horse battery', ...over }
  for (const [label, value] of Object.entries(v)) fireEvent.change(await screen.findByLabelText(label), { target: { value } })
}

test('a server with no accounts sends the login page to setup', async () => {
  moss({ 'GET /api/v1/auth/me': unauthenticated, 'GET /api/v1/auth/setup': setupNeeded })
  renderAt('/login')
  expect(await screen.findByRole('heading', { name: 'Set up KOW' })).toBeInTheDocument()
})

test('setup is closed once an account exists', async () => {
  moss({ 'GET /api/v1/auth/me': unauthenticated, 'GET /api/v1/auth/setup': () => json(200, { needs_setup: false }) })
  renderAt('/admin/setup')
  expect(await screen.findByRole('heading', { name: 'Sign in' })).toBeInTheDocument()
})

test('setupProblem names the first broken rule', () => {
  const ok = { username: 'ada', password: 'correct horse battery', confirm: 'correct horse battery' }
  expect(setupProblem(ok)).toBeNull()
  expect(setupProblem({ ...ok, username: 'Ada!' })).toContain('Username')
  expect(setupProblem({ ...ok, password: 'short', confirm: 'short' })).toContain('at least 12')
  expect(setupProblem({ ...ok, confirm: 'different' })).toContain('do not match')
})

test('setup checks the rules before sending anything', async () => {
  const fetchMock = moss({ 'GET /api/v1/auth/me': unauthenticated, 'GET /api/v1/auth/setup': setupNeeded })
  renderAt('/admin/setup')
  await fillSetup({ Password: 'short', 'Confirm password': 'short' })
  fireEvent.click(screen.getByRole('button', { name: 'Create administrator' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('at least 12')
  expect(fetchMock.mock.calls.some(([url, init]) => url === '/api/v1/auth/setup' && init?.method === 'POST')).toBe(false)
})

test('a wrong setup code says so', async () => {
  moss({
    'GET /api/v1/auth/me': unauthenticated,
    'GET /api/v1/auth/setup': setupNeeded,
    'POST /api/v1/auth/setup': () => json(403, { error: { code: 'invalid_setup_code', message: 'no' } }),
  })
  renderAt('/admin/setup')
  await fillSetup()
  fireEvent.click(screen.getByRole('button', { name: 'Create administrator' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('setup code is wrong')
})

test('creating the first administrator signs them in', async () => {
  const fetchMock = moss({
    'GET /api/v1/auth/me': unauthenticated,
    'GET /api/v1/auth/setup': setupNeeded,
    'POST /api/v1/auth/setup': () => json(200, { token: 't', expires_at: '2030-01-01T00:00:00Z', user: admin }),
  })
  renderAt('/admin/setup')
  await fillSetup()
  fireEvent.click(screen.getByRole('button', { name: 'Create administrator' }))
  expect(await screen.findByRole('button', { name: 'Account menu' })).toHaveTextContent('AL')
  const post = fetchMock.mock.calls.find(([url, init]) => url === '/api/v1/auth/setup' && init?.method === 'POST')
  expect(JSON.parse(String(post?.[1]?.body))).toEqual({ setup_code: 'abc123', username: 'ada', display_name: 'Ada Lovelace', password: 'correct horse battery' })
})
