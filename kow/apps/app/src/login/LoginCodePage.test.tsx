import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { StrictMode } from 'react'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { LoginCodePage } from './LoginCodePage'

const user = { id: 'u', username: 'ann', display_name: 'Ann', is_admin: false }
const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })
const err = (status: number, code: string) => json(status, { error: { code, message: code } })

let calls: { key: string; body: unknown }[]
let routes: Record<string, (body: unknown) => Response>

function mock(passkeys: boolean) {
  calls = []
  routes = {
    'GET /api/v1/auth/me': () => err(401, 'unauthenticated'),
    'GET /api/v1/server': () => json(200, { name: '', version: 'dev', spec_version: '1', signin: { methods: passkeys ? ['passkey', 'password'] : ['password'], artwork: 'forest' }, oidc_provider: false }),
    'POST /api/v1/auth/login-code': () => json(200, { token: 't', expires_at: '2030-01-01T00:00:00Z', user }),
  }
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const key = `${init?.method ?? 'GET'} ${url}`
    const body = init?.body ? JSON.parse(String(init.body)) : undefined
    calls.push({ key, body })
    return routes[key]?.(body) ?? err(404, 'not_found')
  }))
}

function Where() { const l = useLocation(); return <p data-testid="where">{l.pathname}</p> }
const view = () => render(
  <StrictMode>
    <QueryClientProvider client={new QueryClient()}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/login/code/secret-code']}>
          <Where />
          <Routes>
            <Route path="/login/code/:code?" element={<LoginCodePage />} />
            <Route path="/login" element={<p>login page</p>} />
            <Route path="/" element={<p>home page</p>} />
          </Routes>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>
  </StrictMode>,
)

const redeems = () => calls.filter((c) => c.key === 'POST /api/v1/auth/login-code')

beforeEach(() => {
  mock(true)
  vi.stubGlobal('PublicKeyCredential', function () {})
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('signs in once, drops the code from the address, offers a passkey, and Not now goes home', async () => {
  view()
  expect(await screen.findByText("You're signed in")).toBeInTheDocument()
  expect(screen.getByText('Add a passkey so you can sign in next time without a link?')).toBeInTheDocument()
  expect(redeems()).toHaveLength(1)
  expect(redeems()[0]!.body).toEqual({ code: 'secret-code' })
  expect(screen.getByTestId('where')).toHaveTextContent(/^\/login\/code$/)
  fireEvent.click(screen.getByRole('button', { name: 'Not now' }))
  expect(await screen.findByText('home page')).toBeInTheDocument()
})

test('Add a passkey registers one and goes home', async () => {
  routes['POST /api/v1/auth/passkeys/register/start'] = () => json(200, { ceremony_id: 'c1', options: { publicKey: { challenge: 'AQI', user: { id: 'AQ' } } } })
  routes['POST /api/v1/auth/passkeys/register/finish'] = () => json(201, { id: 'p', name: 'x', created_at: '2026-01-01T00:00:00Z', last_used_at: null, backup_eligible: false, backup_state: false })
  vi.stubGlobal('navigator', { credentials: { create: vi.fn(async () => ({ toJSON: () => ({ id: 'cred' }) })) } })
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Add a passkey' }))
  expect(await screen.findByText('home page')).toBeInTheDocument()
})

test('goes straight home when passkeys are off', async () => {
  mock(false)
  view()
  expect(await screen.findByText('home page')).toBeInTheDocument()
  expect(redeems()).toHaveLength(1)
})

test('goes straight home when the browser has no passkeys', async () => {
  vi.unstubAllGlobals()
  mock(true)
  view()
  expect(await screen.findByText('home page')).toBeInTheDocument()
})

test('a bad code shows the explanation and a link to sign in', async () => {
  routes['POST /api/v1/auth/login-code'] = () => err(401, 'invalid_login_code')
  view()
  expect(await screen.findByText(/This sign-in link doesn't work\. It may be used, expired or replaced by a newer link\. Ask your admin for a new one\./)).toBeInTheDocument()
  expect(screen.getByRole('link', { name: 'Go to sign in' })).toBeInTheDocument()
  await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent(/^\/login\/code$/))
  expect(redeems()).toHaveLength(1)
})
