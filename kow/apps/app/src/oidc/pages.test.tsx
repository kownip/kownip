import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { AuthorizePage } from './AuthorizePage'
import { AuthorizeErrorPage } from './AuthorizeErrorPage'
import { LogoutPage } from './LogoutPage'
import { SignedOutPage } from './SignedOutPage'
import * as handoff from './handoff'

const user = { id: 'u', username: 'ann', display_name: 'Ann', is_admin: false }
const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })
const apiError = (status: number, code: string) => json(status, { error: { code, message: code } })

type Handler = (body: unknown) => Response
let calls: { key: string; body: unknown }[]
function mockApi(routes: Record<string, Handler | Response>, signedIn = true) {
  calls = []
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const key = `${init?.method ?? 'GET'} ${url}`
    const body = init?.body ? JSON.parse(String(init.body)) : undefined
    calls.push({ key, body })
    if (key === 'GET /api/v1/auth/me') return signedIn ? json(200, user) : apiError(401, 'unauthenticated')
    const route = routes[key]
    if (!route) return apiError(404, 'not_found')
    return route instanceof Response ? route.clone() : route(body)
  }))
}

function Where() { const l = useLocation(); return <p data-testid="where">{l.pathname + l.search}</p> }
const renderAt = (path: string) => render(
  <QueryClientProvider client={new QueryClient()}>
    <AuthProvider>
      <MemoryRouter initialEntries={[path]}>
        <Where />
        <Routes>
          <Route path="/authorize/:id" element={<AuthorizePage />} />
          <Route path="/authorize-error" element={<AuthorizeErrorPage />} />
          <Route path="/logout/:id" element={<LogoutPage />} />
          <Route path="/signed-out" element={<SignedOutPage />} />
          <Route path="/login" element={<p>login page</p>} />
        </Routes>
      </MemoryRouter>
    </AuthProvider>
  </QueryClientProvider>,
)

const GET = 'GET /api/v1/oidc/interactions/i1'
const COMPLETE = 'POST /api/v1/oidc/interactions/i1/complete'
const consent = { client_id: 'g', client_name: 'Grafana', scopes: ['openid', 'email', 'weird'], force_login: false, consent_required: true }
const result = { redirect_to: 'https://g.test/cb?code=1', response_mode: 'query', params: [] }

let leave: ReturnType<typeof vi.spyOn>
beforeEach(() => { leave = vi.spyOn(handoff, 'leaveForApp').mockReturnValue(true) })
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks() })

test('authorize: an unknown request shows the expired card', async () => {
  mockApi({ [GET]: apiError(404, 'not_found') })
  renderAt('/authorize/i1')
  expect(await screen.findByText(/expired or was already used/)).toBeInTheDocument()
  expect(screen.queryByRole('button')).toBeNull()
})

test('authorize: signed out goes to sign-in with next', async () => {
  mockApi({}, false)
  renderAt('/authorize/i1')
  await screen.findByText('login page')
  expect(screen.getByTestId('where')).toHaveTextContent('/login?next=%2Fauthorize%2Fi1')
})

test('authorize: consent lists the scopes and Allow completes with approve true', async () => {
  mockApi({ [GET]: json(200, consent), [COMPLETE]: json(200, result) })
  renderAt('/authorize/i1')
  expect(await screen.findByRole('heading', { name: 'Grafana wants to use your kownip account' })).toBeInTheDocument()
  expect(screen.getByText('know who you are')).toBeInTheDocument()
  expect(screen.getByText('see your email address')).toBeInTheDocument()
  expect(screen.getByText('weird')).toBeInTheDocument()
  expect(screen.getByText(/Signed in as Ann/)).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Allow' }))
  await waitFor(() => expect(leave).toHaveBeenCalledWith(result))
  expect(calls.find((c) => c.key === COMPLETE)?.body).toEqual({ approve: true })
})

test('authorize: Deny completes with approve false', async () => {
  mockApi({ [GET]: json(200, consent), [COMPLETE]: json(200, result) })
  renderAt('/authorize/i1')
  fireEvent.click(await screen.findByRole('button', { name: 'Deny' }))
  await waitFor(() => expect(leave).toHaveBeenCalled())
  expect(calls.find((c) => c.key === COMPLETE)?.body).toEqual({ approve: false })
})

test('authorize: Not you signs out and goes to sign-in', async () => {
  mockApi({ [GET]: json(200, consent), 'POST /api/v1/auth/logout': json(204) })
  renderAt('/authorize/i1')
  fireEvent.click(await screen.findByRole('button', { name: 'Not you?' }))
  await screen.findByText('login page')
  expect(screen.getByTestId('where')).toHaveTextContent('/login?next=%2Fauthorize%2Fi1')
})

test('authorize: with no consent needed it completes without a click', async () => {
  mockApi({ [GET]: json(200, { ...consent, consent_required: false }), [COMPLETE]: json(200, result) })
  renderAt('/authorize/i1')
  await waitFor(() => expect(leave).toHaveBeenCalledWith(result))
  expect(calls.filter((c) => c.key === COMPLETE)).toHaveLength(1)
})

test('authorize: a fresh sign-in is asked for, then the same call is retried', async () => {
  let n = 0
  mockApi({
    [GET]: json(200, { ...consent, force_login: true }),
    [COMPLETE]: () => (++n === 1 ? apiError(409, 'reauthentication_required') : json(200, result)),
    'POST /api/v1/auth/login': (body) => ((body as { password: string }).password === 'good' ? json(200, { token: 't', user }) : apiError(401, 'invalid_credentials')),
  })
  renderAt('/authorize/i1')
  fireEvent.click(await screen.findByRole('button', { name: 'Allow' }))
  expect(await screen.findByRole('heading', { name: "Confirm it's you" })).toBeInTheDocument()
  fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'bad' } })
  fireEvent.click(screen.getByRole('button', { name: 'Continue' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Wrong username or password.')
  expect(n).toBe(1)
  fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'good' } })
  fireEvent.click(screen.getByRole('button', { name: 'Continue' }))
  await waitFor(() => expect(leave).toHaveBeenCalledWith(result))
  expect(calls.filter((c) => c.key === COMPLETE).map((c) => c.body)).toEqual([{ approve: true }, { approve: true }])
  expect(calls.findLast((c) => c.key === 'POST /api/v1/auth/login')?.body).toEqual({ username: 'ann', password: 'good' })
})

test('authorize: an unsafe address is refused with a message', async () => {
  leave.mockReturnValue(false)
  mockApi({ [GET]: json(200, consent), [COMPLETE]: json(200, { ...result, redirect_to: 'javascript:alert(1)' }) })
  renderAt('/authorize/i1')
  fireEvent.click(await screen.findByRole('button', { name: 'Allow' }))
  expect(await screen.findByText(/not safe/)).toBeInTheDocument()
})

test('authorize-error names a sign-out request as one', () => {
  renderAt('/authorize-error?error=invalid_request&error_description=x&during=logout')
  expect(screen.getByRole('heading', { name: "This sign-out request can't be used" })).toBeInTheDocument()
})

test('authorize-error shows the description as plain text and the code', () => {
  renderAt('/authorize-error?error=invalid_client&error_description=' + encodeURIComponent('Bad <b>client</b>'))
  expect(screen.getByRole('heading', { name: "This sign-in request can't be used" })).toBeInTheDocument()
  expect(screen.getByText('Bad <b>client</b>')).toBeInTheDocument()
  expect(document.querySelector('.auth-main b')).toBeNull()
  expect(screen.getByText('invalid_client')).toBeInTheDocument()
  expect(screen.queryByRole('link')).toBeNull()
})

test('signed-out page links to sign-in', () => {
  renderAt('/signed-out')
  expect(screen.getByText('You are signed out of kownip.')).toBeInTheDocument()
  expect(screen.getByRole('link', { name: 'Sign in' })).toHaveAttribute('href', '/login')
})

const LGET = 'GET /api/v1/oidc/logouts/l1'
const LDONE = 'POST /api/v1/oidc/logouts/l1/complete'

test('logout: Sign out clears local auth without a second sign-out call, then leaves', async () => {
  const assign = vi.fn()
  vi.stubGlobal('location', { href: 'http://kow.test/app/', origin: 'http://kow.test', pathname: '/app/', hash: '', assign })
  mockApi({ [LGET]: json(200, { client_name: 'Grafana' }), [LDONE]: json(200, { redirect_to: 'https://g.test/bye' }) })
  renderAt('/logout/l1')
  fireEvent.click(await screen.findByRole('button', { name: 'Sign out' }))
  await waitFor(() => expect(assign).toHaveBeenCalledWith('https://g.test/bye'))
  expect(calls.find((c) => c.key === LDONE)?.body).toEqual({ confirm: true })
  expect(calls.some((c) => c.key === 'POST /api/v1/auth/logout')).toBe(false)
})

test('logout: Stay signed in sends confirm false and keeps auth', async () => {
  const assign = vi.fn()
  vi.stubGlobal('location', { href: 'http://kow.test/app/', origin: 'http://kow.test', pathname: '/app/', hash: '', assign })
  mockApi({ [LGET]: json(200, { client_name: null }), [LDONE]: json(200, { redirect_to: 'https://g.test/back' }) })
  renderAt('/logout/l1')
  expect(await screen.findByRole('heading', { name: 'An app wants to sign you out of kownip' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Stay signed in' }))
  await waitFor(() => expect(assign).toHaveBeenCalledWith('https://g.test/back'))
  expect(calls.find((c) => c.key === LDONE)?.body).toEqual({ confirm: false })
  expect(screen.getByTestId('where')).toHaveTextContent('/logout/l1')
})

test('logout: an unknown request shows the expired card', async () => {
  mockApi({ [LGET]: apiError(404, 'not_found') })
  renderAt('/logout/l1')
  expect(await screen.findByText(/expired or was already used/)).toBeInTheDocument()
})
