import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { ToastProvider } from '@kow/shared'
import { RecentSignInProvider } from '../api/recentSignIn'
import { SignInProviders } from './SignInProviders'
import { confirmItsMe, withRecentSignInCheck } from '../testRecentSignIn'

const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })
const refuse = (status: number, code: string, details?: unknown) => json(status, { error: { code, message: `${code} message`, details } })

type Provider = Record<string, unknown> & { id: string; label: string; issuer: string }

const stored = (id: string, extra: Partial<Provider> = {}): Provider => ({
  id, label: 'Pocket ID', enabled: false, issuer: 'https://id.home.example', client_id: 'kownip', client_secret_set: true,
  scopes: 'openid profile email', unknown_users: 'refuse', role_ids: [], allow_http: false, ca_cert: null,
  redirect_uri: `https://media.example/auth/external/${id}/callback`, link_count: 0, pending_count: 0,
  status: { checked_at: null, error: null }, position: 0, created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z', ...extra,
})

let providers: Provider[]
let sent: { method: string; path: string; query: string; body: unknown }[]
let answers: Record<string, () => Response>

function fakeMoss() {
  return vi.fn(async (url: string, init?: RequestInit) => {
    const [path, query = ''] = url.split('?') as [string, string?]
    const method = init?.method ?? 'GET'
    const body: unknown = init?.body ? JSON.parse(String(init.body)) : undefined
    sent.push({ method, path, query, body })
    const fixed = answers[`${method} ${path}${query ? `?${query}` : ''}`] ?? answers[`${method} ${path}`]
    if (fixed) return fixed()
    if (path === '/api/v1/server') return json(200, { signin: { methods: ['password'], providers: [] } })
    if (path === '/api/v1/admin/roles') return json(200, { items: [{ id: 'r-family', name: 'family', created_at: '2026-01-01T00:00:00Z' }] })
    if (path === '/api/v1/admin/sign-in-providers' && method === 'GET') return json(200, { items: providers })
    if (path === '/api/v1/admin/sign-in-providers' && method === 'POST') {
      const made = stored('p-new', body as Partial<Provider>)
      providers = [...providers, made]
      return json(201, made)
    }
    const one = /^\/api\/v1\/admin\/sign-in-providers\/([^/]+)$/.exec(path)
    if (one && method === 'PUT') {
      const next = { ...providers.find((p) => p.id === one[1])!, ...(body as object) }
      providers = providers.map((p) => (p.id === one[1] ? next : p))
      return json(200, next)
    }
    if (one && method === 'DELETE') {
      providers = providers.filter((p) => p.id !== one[1])
      return json(204)
    }
    return refuse(404, 'not_found')
  })
}

beforeEach(() => {
  providers = [stored('p1')]
  sent = []
  answers = {}
  vi.stubGlobal('fetch', fakeMoss())
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const show = (publicUrlSet = true) => render(
  <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <ToastProvider>
      <RecentSignInProvider>
        <MemoryRouter initialEntries={['/admin/settings?area=signin']}>
          <SignInProviders publicUrlSet={publicUrlSet} />
        </MemoryRouter>
      </RecentSignInProvider>
    </ToastProvider>
  </QueryClientProvider>,
)

const dialog = (name: RegExp | string) => screen.findByRole('dialog', { name })
const sentTo = (method: string, path: string) => sent.filter((s) => s.method === method && s.path === path)

test('lists the providers as cards with their state', async () => {
  providers = [stored('p1', { enabled: true, link_count: 2, pending_count: 1 })]
  show()
  const card = (await screen.findByRole('button', { name: 'Edit Pocket ID' })).closest('li')!
  expect(within(card).getByText('On')).toBeInTheDocument()
  expect(within(card).getByText('id.home.example')).toBeInTheDocument()
  expect(within(card).getByText('2 linked accounts')).toBeInTheDocument()
  expect(within(card).getByText('1 waiting for approval')).toBeInTheDocument()
})

test('a provider whose last check failed says why in plain words', async () => {
  providers = [stored('p1', { enabled: true, status: { checked_at: '2026-12-01T00:00:00Z', error: 'dns' } })]
  show()
  expect(await screen.findByText('kownip cannot find the host name of the issuer.')).toBeInTheDocument()
})

test('with no public URL a warning links to the setting', async () => {
  show(false)
  const link = await screen.findByRole('link', { name: 'Set the public URL' })
  expect(link.getAttribute('href')).toContain('setting=admin.settings.server.public_url')
})

test('adding a provider saves it off, then keeps the dialog open on it with the redirect URI', async () => {
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Add provider' }))
  const form = await dialog('Add sign-in provider')
  fireEvent.change(within(form).getByLabelText('Label'), { target: { value: 'Authelia' } })
  fireEvent.change(within(form).getByLabelText('Issuer URL'), { target: { value: 'https://auth.home.example' } })
  fireEvent.change(within(form).getByLabelText('Client ID'), { target: { value: 'kownip' } })
  fireEvent.change(within(form).getByLabelText('Client secret'), { target: { value: 's3cret' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  const edit = await dialog('Edit Authelia')
  expect(sentTo('POST', '/api/v1/admin/sign-in-providers')[0]?.body).toEqual({
    label: 'Authelia', issuer: 'https://auth.home.example', client_id: 'kownip', client_secret: 's3cret',
    scopes: 'openid profile email', unknown_users: 'refuse', role_ids: [], allow_http: false, ca_cert: null, enabled: false,
  })
  expect(within(edit).getByText(/Added\. Copy the redirect URI/)).toBeInTheDocument()
  expect(within(edit).getByText('https://media.example/auth/external/p-new/callback')).toBeInTheDocument()
  expect(within(edit).getByRole('button', { name: 'Copy the redirect URI' })).toBeInTheDocument()
})

test('an empty secret on an edit keeps the stored one, and the position is kept', async () => {
  providers = [stored('p1', { position: 3 })]
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  expect(within(form).getByLabelText('Client secret')).toHaveAttribute('placeholder', 'Saved. Type to replace.')
  fireEvent.change(within(form).getByLabelText('Scopes'), { target: { value: 'openid email' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(sentTo('PUT', '/api/v1/admin/sign-in-providers/p1')).toHaveLength(1))
  const body = sentTo('PUT', '/api/v1/admin/sign-in-providers/p1')[0]!.body as Record<string, unknown>
  expect(body).not.toHaveProperty('client_secret')
  expect(body).toMatchObject({ scopes: 'openid email', position: 3 })
})

test('roles show only for Wait for approval and Allow all, and are sent with them', async () => {
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  expect(within(form).queryByText('Roles for new accounts')).toBeNull()
  fireEvent.click(within(form).getByRole('radio', { name: /Wait for approval/ }))
  fireEvent.click(await within(form).findByRole('switch', { name: 'family' }))
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(sentTo('PUT', '/api/v1/admin/sign-in-providers/p1')).toHaveLength(1))
  expect(sentTo('PUT', '/api/v1/admin/sign-in-providers/p1')[0]!.body).toMatchObject({ unknown_users: 'pending', role_ids: ['r-family'] })
})

test.each([
  ['invalid_provider_field', 400, { field: 'scopes' }, 'Scopes', 'invalid_provider_field message'],
  ['provider_label_taken', 409, undefined, 'Label', 'A different provider has this label.'],
  ['issuer_taken', 409, undefined, 'Issuer URL', 'A different provider uses this issuer.'],
  ['issuer_has_links', 409, undefined, 'Issuer URL', 'People linked accounts from this issuer, so the issuer cannot change. To use a different issuer, add a new provider.'],
])('%s shows under its field', async (code, status, details, field, text) => {
  answers['PUT /api/v1/admin/sign-in-providers/p1'] = () => refuse(status, code, details)
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  fireEvent.change(within(form).getByLabelText('Label'), { target: { value: 'Pocket' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  expect(await within(form).findByText(text)).toBeInTheDocument()
  expect(within(form).getByLabelText(field)).toHaveAttribute('aria-invalid', 'true')
})

test('turning on with an unreachable provider says why', async () => {
  answers['PUT /api/v1/admin/sign-in-providers/p1'] = () => refuse(502, 'signin_provider_unreachable', { class: 'issuer_mismatch' })
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  fireEvent.click(within(form).getByRole('switch', { name: /^On/ }))
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  expect(await within(form).findByRole('alert')).toHaveTextContent('kownip cannot turn on Pocket ID. The provider gives a different issuer.')
})

test('public_url_required links to the public URL setting', async () => {
  answers['PUT /api/v1/admin/sign-in-providers/p1'] = () => refuse(409, 'public_url_required')
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  fireEvent.click(within(form).getByRole('switch', { name: /^On/ }))
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  expect(await within(form).findByRole('link', { name: 'Open the public URL setting' })).toBeInTheDocument()
})

test('a provider with no redirect URI explains the public URL', async () => {
  providers = [stored('p1', { redirect_uri: null })]
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  expect(within(form).getByText(/The redirect URI shows when the public URL is set/)).toBeInTheDocument()
})

test('Test connection shows what the provider publishes', async () => {
  answers['POST /api/v1/admin/sign-in-providers/p1/test'] = () => json(200, {
    issuer: 'https://id.home.example', authorization_endpoint: 'a', token_endpoint: 't', userinfo_endpoint: null, signing_keys: 2,
  })
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  fireEvent.click(within(form).getByRole('button', { name: 'Test connection' }))
  expect(await within(form).findByRole('status')).toHaveTextContent('Found https://id.home.example: sign-in page, token endpoint and 2 signing keys.')
})

test('a failed test names the failure class in plain words', async () => {
  answers['POST /api/v1/admin/sign-in-providers/p1/test'] = () => refuse(502, 'signin_provider_unreachable', { class: 'http_status 503' })
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  fireEvent.click(within(form).getByRole('button', { name: 'Test connection' }))
  expect(await within(form).findByRole('alert')).toHaveTextContent('The test failed. The provider answered with HTTP status 503.')
})

test('delete with dependents offers to remove the links too', async () => {
  answers['DELETE /api/v1/admin/sign-in-providers/p1'] = () => refuse(409, 'provider_has_dependents', { count: 2 })
  answers['DELETE /api/v1/admin/sign-in-providers/p1?dependents=remove'] = () => { providers = []; return json(204) }
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  fireEvent.click(within(form).getByRole('button', { name: 'Delete' }))
  const ask = (await screen.findByText('Delete Pocket ID?')).closest('[role="alertdialog"]') as HTMLElement
  fireEvent.click(within(ask).getByRole('button', { name: 'Delete' }))
  const second = await screen.findByText('2 people can sign in only with Pocket ID.')
  fireEvent.click(within(second.closest('[role="alertdialog"]') as HTMLElement).getByRole('button', { name: 'Remove links too' }))
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Edit Pocket ID' })).toBeNull())
  expect(sent.some((s) => s.method === 'DELETE' && s.query === 'dependents=remove')).toBe(true)
})

/** moss wants a recent sign-in for every provider write. */
function oldSignIn() {
  const check = withRecentSignInCheck(fakeMoss(), (method, path) => method !== 'GET' && path.startsWith('/api/v1/admin/sign-in-providers') && !path.endsWith('/test'))
  vi.stubGlobal('fetch', check.fetch)
  return check.state
}

test('adding a provider that needs a recent sign-in asks "Confirm it\'s you", then saves', async () => {
  const state = oldSignIn()
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Add provider' }))
  const form = await dialog('Add sign-in provider')
  fireEvent.change(within(form).getByLabelText('Label'), { target: { value: 'Authelia' } })
  fireEvent.change(within(form).getByLabelText('Issuer URL'), { target: { value: 'https://auth.home.example' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  await confirmItsMe()
  expect(await dialog('Edit Authelia')).toBeInTheDocument()
  expect(state.guardedCalls).toEqual(['POST /api/v1/admin/sign-in-providers', 'POST /api/v1/admin/sign-in-providers'])
})

test('deleting a provider that needs a recent sign-in asks "Confirm it\'s you", then deletes', async () => {
  const state = oldSignIn()
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Pocket ID' }))
  const form = await dialog('Edit Pocket ID')
  fireEvent.click(within(form).getByRole('button', { name: 'Delete' }))
  const ask = (await screen.findByText('Delete Pocket ID?')).closest('[role="alertdialog"]') as HTMLElement
  fireEvent.click(within(ask).getByRole('button', { name: 'Delete' }))
  await confirmItsMe()
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Edit Pocket ID' })).toBeNull())
  expect(state.guardedCalls).toEqual(['DELETE /api/v1/admin/sign-in-providers/p1', 'DELETE /api/v1/admin/sign-in-providers/p1'])
})
