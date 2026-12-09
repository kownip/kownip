import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { StrictMode } from 'react'
import { AuthProvider } from '../api/auth'
import { createQueryClient } from '../api/queryClient'
import { Login } from './Login'

const user = { id: 'u', username: 'ann', display_name: 'Ann', is_admin: false }
const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })
const err = (status: number, code: string) => json(status, { error: { code, message: code } })

let calls: string[]
let routes: Record<string, () => Response>
let credentials: { get: ReturnType<typeof vi.fn> }

type Method = 'passkey' | 'password'

function mock(methods: Method[] = ['passkey', 'password'], name = '') {
  calls = []
  routes = {
    'GET /api/v1/auth/me': () => err(401, 'unauthenticated'),
    'GET /api/v1/auth/setup': () => json(200, { needs_setup: false }),
    'GET /api/v1/server': () => json(200, { name, version: 'dev', spec_version: '1', signin: { methods, artwork: 'forest' }, oidc_provider: false }),
    'POST /api/v1/auth/passkey/start': () => json(200, { ceremony_id: 'c1', options: { challenge: 'AQI' } }),
    'POST /api/v1/auth/passkey/finish': () => json(200, { token: 't', expires_at: '2030-01-01T00:00:00Z', user }),
  }
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const key = `${init?.method ?? 'GET'} ${url}`
    calls.push(key)
    return routes[key]?.() ?? err(404, 'not_found')
  }))
}

/** A browser with passkeys. `conditional` is whether the autofill ceremony exists. */
function browser(conditional: boolean) {
  vi.stubGlobal('PublicKeyCredential', Object.assign(function () {}, { isConditionalMediationAvailable: async () => conditional }))
  credentials = { get: vi.fn(async () => ({ toJSON: () => ({ id: 'cred' }) })) }
  vi.stubGlobal('navigator', { credentials })
}

const view = (strict = false, client = new QueryClient({ defaultOptions: { queries: { retry: false } } })) => {
  const tree = (
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/login?next=%2Ftitle%2F7']}>
          <Routes>
            <Route path="/login" element={<Login />} />
            <Route path="/title/:id" element={<p>title page</p>} />
          </Routes>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>
  )
  return render(strict ? <StrictMode>{tree}</StrictMode> : tree)
}

beforeEach(() => mock())
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const button = () => screen.queryByRole('button', { name: 'Sign in with a passkey' })
const usePassword = async () => fireEvent.click(await screen.findByRole('button', { name: 'Sign in with a password' }))

test('the passkey button is hidden when the server has passkeys off', async () => {
  mock(['password'])
  browser(false)
  view()
  await screen.findByRole('button', { name: 'Sign in' })
  await waitFor(() => expect(calls).toContain('GET /api/v1/server'))
  expect(button()).toBeNull()
})

test('the passkey button is hidden when the browser has no passkeys', async () => {
  view()
  await screen.findByRole('button', { name: 'Sign in' })
  await waitFor(() => expect(calls).toContain('GET /api/v1/server'))
  await new Promise((r) => setTimeout(r))
  expect(button()).toBeNull()
})

test('the button runs start, get and finish, then goes to next', async () => {
  browser(false)
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Sign in with a passkey' }))
  expect(await screen.findByText('title page')).toBeInTheDocument()
  expect(calls).toEqual(expect.arrayContaining(['POST /api/v1/auth/passkey/start', 'POST /api/v1/auth/passkey/finish']))
  expect(credentials.get).toHaveBeenCalledTimes(1)
  expect(credentials.get.mock.calls[0]![0]).not.toHaveProperty('mediation')
})

test('a rejected passkey says so', async () => {
  browser(false)
  routes['POST /api/v1/auth/passkey/finish'] = () => err(400, 'passkey_rejected')
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Sign in with a passkey' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('That passkey did not work. Try again or use your password.')
})

test('closing the prompt shows nothing', async () => {
  browser(false)
  credentials.get.mockRejectedValue(new DOMException('closed', 'NotAllowedError'))
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Sign in with a passkey' }))
  await waitFor(() => expect(credentials.get).toHaveBeenCalled())
  await new Promise((r) => setTimeout(r))
  expect(screen.queryByRole('alert')).toBeNull()
  expect(calls).not.toContain('POST /api/v1/auth/passkey/finish')
  expect(button()).toBeEnabled()
})

test('autofill starts one conditional ceremony per mount and stops it on unmount', async () => {
  browser(true)
  const signals: AbortSignal[] = []
  credentials.get.mockImplementation(((opts: { signal: AbortSignal }) => { signals.push(opts.signal); return new Promise(() => {}) }) as never)
  const { unmount } = view(true)
  await usePassword()
  expect(await screen.findByLabelText('Username')).toHaveAttribute('autocomplete', 'username webauthn')
  await waitFor(() => expect(credentials.get).toHaveBeenCalled())
  await new Promise((r) => setTimeout(r, 20))
  expect(credentials.get).toHaveBeenCalledTimes(1)
  expect(credentials.get.mock.calls[0]![0]).toMatchObject({ mediation: 'conditional' })
  expect(signals[0]!.aborted).toBe(false)
  unmount()
  expect(signals[0]!.aborted).toBe(true)
})

test('an autofill pick signs in like the button', async () => {
  browser(true)
  view()
  await usePassword()
  expect(await screen.findByText('title page')).toBeInTheDocument()
  expect(credentials.get.mock.calls[0]![0]).toMatchObject({ mediation: 'conditional' })
})

test('the button stops the pending autofill ceremony first', async () => {
  browser(true)
  const signals: AbortSignal[] = []
  // Like a browser: the open autofill request ends with AbortError when it is stopped. The button flow must wait for
  // that, because a browser refuses a second request while the first is still open.
  let autofillOpen = false
  credentials.get.mockImplementationOnce(((opts: { signal: AbortSignal }) => {
    signals.push(opts.signal)
    autofillOpen = true
    return new Promise((_, reject) => opts.signal.addEventListener('abort', () => {
      setTimeout(() => { autofillOpen = false; reject(new DOMException('stopped', 'AbortError')) }, 0)
    }))
  }) as never)
  credentials.get.mockImplementationOnce((async () => {
    if (autofillOpen) throw new DOMException('A request is already pending.', 'NotAllowedError')
    return { toJSON: () => ({ id: 'cred' }) }
  }) as never)
  view()
  await usePassword()
  await waitFor(() => expect(signals).toHaveLength(1))
  fireEvent.click(screen.getByRole('button', { name: 'Other ways to sign in' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Sign in with a passkey' }))
  expect(signals[0]!.aborted).toBe(true)
  expect(await screen.findByText('title page')).toBeInTheDocument()
})

test('with both methods, the page offers a choice and the password option opens the form', async () => {
  browser(false)
  mock(['passkey', 'password'], 'Home Media')
  view()
  expect(await screen.findByRole('heading', { name: 'Sign in to Home Media' })).toBeInTheDocument()
  expect(button()).toBeInTheDocument()
  expect(screen.queryByLabelText('Username')).toBeNull()
  await usePassword()
  expect(await screen.findByLabelText('Username')).toHaveFocus()
  expect(button()).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Other ways to sign in' }))
  expect(await screen.findByRole('button', { name: 'Sign in with a password' })).toBeInTheDocument()
})

test('with no server name, the title says kownip', async () => {
  mock(['password'])
  view()
  expect(await screen.findByRole('heading', { name: 'Sign in to kownip' })).toBeInTheDocument()
})

test('passkey only shows the passkey button, no password form, and how to get a link', async () => {
  browser(false)
  mock(['passkey'])
  view()
  expect(await screen.findByRole('button', { name: 'Sign in with a passkey' })).toBeInTheDocument()
  expect(screen.queryByLabelText('Password')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Sign in with a password' })).toBeNull()
  expect(screen.getByText('No passkey? Ask your admin for a sign-in link.')).toBeInTheDocument()
})

test('passkey only, a rejected passkey does not point at a password', async () => {
  browser(false)
  mock(['passkey'])
  routes['POST /api/v1/auth/passkey/finish'] = () => err(400, 'passkey_rejected')
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Sign in with a passkey' }))
  expect(await screen.findByRole('alert')).toHaveTextContent(/^That passkey did not work. Try again.$/)
})

test('passkey only in a browser with no passkeys says what to do', async () => {
  mock(['passkey'])
  view()
  expect(await screen.findByText('This server signs in with passkeys only, and this browser cannot use passkeys.')).toBeInTheDocument()
  expect(screen.queryByRole('button')).toBeNull()
})

test('a password refused because passwords are off says so and asks the server again', async () => {
  mock(['password'])
  routes['POST /api/v1/auth/login'] = () => err(403, 'password_signin_off')
  view()
  fireEvent.change(await screen.findByLabelText('Username'), { target: { value: 'ann' } })
  fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'pw' } })
  fireEvent.click(screen.getByRole('button', { name: 'Sign in' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Password sign-in is off. Sign in with a passkey.')
  await waitFor(() => expect(calls.filter((c) => c === 'GET /api/v1/server').length).toBeGreaterThan(1))
})

test('a signed-out load keeps the page: the late "who am I" 401 does not clear the login queries', async () => {
  // The 401 for `me` arrives after the form has drawn. It used to clear the whole query cache, so the page went blank,
  // asked for the server info and setup again, and drew the form a second time.
  mock(['password'])
  let answerMe: () => void = () => {}
  const me = new Promise<void>((resolve) => { answerMe = resolve })
  const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
    const key = `${init?.method ?? 'GET'} ${url}`
    calls.push(key)
    if (key === 'GET /api/v1/auth/me') await me
    return routes[key]?.() ?? err(404, 'not_found')
  })
  vi.stubGlobal('fetch', fetchMock)
  view()
  const field = await screen.findByLabelText('Username')
  answerMe()
  await waitFor(() => expect(calls).toContain('GET /api/v1/auth/me'))
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(screen.getByLabelText('Username')).toBe(field)
  expect(calls.filter((c) => c === 'GET /api/v1/server')).toHaveLength(1)
  expect(calls.filter((c) => c === 'GET /api/v1/auth/setup')).toHaveLength(1)
})

const serverAsks = () => calls.filter((c) => c === 'GET /api/v1/server').length

// K-T3: a failed question about the server was asked again without end. The failed query is asked again by every new
// reader, asking puts it back to pending, the page then showed no form and dropped the picture, and the picture
// came back when the answer failed again.
test('a server that answers 404 to its info is asked once, and the password form shows', async () => {
  routes['GET /api/v1/server'] = () => err(404, 'not_found')
  browser(false)
  view()
  await screen.findByRole('button', { name: 'Sign in' })
  await new Promise((r) => setTimeout(r, 300))
  expect(serverAsks()).toBe(1)
  expect(screen.getByLabelText('Username')).toBeInTheDocument()
})

test('a server that answers 500 to its info is asked three times (the retries of the app) in 30 seconds, not more', async () => {
  routes['GET /api/v1/server'] = () => err(500, 'internal')
  browser(false)
  vi.useFakeTimers()
  try {
    view(false, createQueryClient())
    for (let i = 0; i < 30; i++) await vi.advanceTimersByTimeAsync(1000)
    expect(serverAsks()).toBe(3)
    expect(screen.getByLabelText('Username')).toBeInTheDocument()
  } finally {
    vi.useRealTimers()
  }
})
