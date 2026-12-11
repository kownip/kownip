import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { AuthProvider } from '@kow/shared'
import { cancelConfirm, confirmItsMe, withRecentSignInCheck } from '../testRecentSignIn'

interface Client {
  id: string; name: string; redirect_uris: string[]; post_logout_redirect_uris: string[]; is_public: boolean; require_pkce: boolean
  skip_consent: boolean; allow_http_redirects: boolean; access_token_ttl_s: number; refresh_token_ttl_s: number; role_ids: string[]
  created_at: string; updated_at: string
}

const made = (id: string, name: string, extra: Partial<Client> = {}): Client => ({
  id, name, redirect_uris: ['https://wiki.example.com/cb'], post_logout_redirect_uris: [], is_public: false, require_pkce: false,
  skip_consent: false, allow_http_redirects: false, access_token_ttl_s: 3600, refresh_token_ttl_s: 2592000, role_ids: [],
  created_at: '2026-03-18T18:02:00Z', updated_at: '2026-03-18T18:02:00Z', ...extra,
})

const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })
const refuse = (status: number, code: string, details?: unknown, message = code) => json(status, { error: { code, message, details } })

let calls: { key: string; body: unknown }[]
let clients: Client[]
let secrets: { id: string; prefix: string; created_at: string; last_used_at: string | null }[]
let providerOn: boolean
let createRefusal: Response | undefined

beforeEach(() => {
  localStorage.clear()
  providerOn = true
  createRefusal = undefined
  calls = []
  clients = [
    made('c-wiki', 'Wiki', { role_ids: ['r-family'] }),
    made('c-phone', 'Phone app', { is_public: true, require_pkce: true }),
  ]
  secrets = [{ id: 's1', prefix: 'abcd', created_at: '2026-03-18T18:02:00Z', last_used_at: null }]
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.split('?')[0]!
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) : undefined
    calls.push({ key: `${method} ${path}`, body })
    if (path === '/api/v1/auth/me') return json(200, { id: 'u-ada', username: 'ada', display_name: 'Ada', is_admin: true, disabled: false, created_at: '', updated_at: '' })
    if (path === '/api/v1/server') return json(200, { name: '', version: 'dev', spec_version: '1', signin: { methods: ['passkey', 'password'], artwork: 'forest' }, oidc_provider: providerOn })
    if (path === '/api/v1/admin/roles') return json(200, { items: [{ id: 'r-family', name: 'family', created_at: '', member_count: 1, library_ids: [] }, { id: 'r-kids', name: 'kids', created_at: '', member_count: 0, library_ids: [] }] })
    if (path === '/api/v1/admin/users') return json(200, { items: [{ id: 'u-linus', username: 'linus', display_name: 'Linus', is_admin: false, disabled: false, created_at: '', updated_at: '' }], next_cursor: null })
    if (path === '/.well-known/openid-configuration') return json(200, { issuer: 'https://kownip.example.com' })
    if (path === '/api/v1/admin/oidc/keys/rotate') return json(200, { kid: 'k2' })
    if (path === '/api/v1/admin/oidc/clients' && method === 'GET') return json(200, { items: clients })
    if (path === '/api/v1/admin/oidc/clients' && method === 'POST') {
      if (createRefusal) return createRefusal
      const c = made('c-new', body.name, body)
      clients = [...clients, c]
      return json(201, { client: c, secret: body.is_public ? null : 'sekret-value-1' })
    }
    const preview = path.match(/^\/api\/v1\/admin\/oidc\/clients\/([^/]+)\/preview\/([^/]+)$/)
    if (preview) return json(200, { allowed: true, id_token: { sub: 'u-linus', name: 'Linus' }, userinfo: { email: 'linus@example.com', groups: ['family'] }, access_token: { aud: preview[1] } })
    const secretOne = path.match(/^\/api\/v1\/admin\/oidc\/clients\/([^/]+)\/secrets\/([^/]+)$/)
    if (secretOne && method === 'DELETE') { secrets = secrets.filter((s) => s.id !== secretOne[2]); return json(204) }
    if (path.endsWith('/secrets') && method === 'GET') return json(200, { items: secrets })
    if (path.endsWith('/secrets') && method === 'POST') {
      const s = { id: 's2', prefix: 'wxyz', created_at: '2026-03-19T00:00:00Z', last_used_at: null }
      secrets = [...secrets, s]
      return json(201, { ...s, secret: 'second-secret-2' })
    }
    const one = path.match(/^\/api\/v1\/admin\/oidc\/clients\/([^/]+)$/)
    if (one) {
      const c = clients.find((x) => x.id === one[1])
      if (!c) return refuse(404, 'not_found')
      if (method === 'PUT') { const next = { ...c, ...body }; clients = clients.map((x) => (x.id === c.id ? next : x)); return json(200, next) }
      if (method === 'DELETE') { clients = clients.filter((x) => x.id !== c.id); return json(204) }
      return json(200, c)
    }
    return json(404, {})
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

function renderApps() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[adminPath('/apps')]}>
          <PagesMount />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

const toolbar = () => screen.getByRole('toolbar', { name: 'App actions' })
const table = () => screen.getByRole('table', { name: 'Apps' })
const rowOf = (name: string) => within(table()).getByText(name).closest('tr')!
const sent = (key: string) => calls.filter((c) => c.key === key)

test('says why when the server is not a provider, and shows no table', async () => {
  providerOn = false
  renderApps()
  expect(await screen.findByText('Signing in to other apps is off')).toBeTruthy()
  expect(screen.getByText(/uses https, or is localhost/)).toBeTruthy()
  expect(screen.queryByRole('table', { name: 'Apps' })).toBeNull()
  expect(sent('GET /api/v1/admin/oidc/clients')).toHaveLength(0)
})

test('lists the apps with type and allowed roles', async () => {
  renderApps()
  await screen.findByText('Wiki')
  expect(within(toolbar()).getByText('2 apps · 1 public')).toBeTruthy()
  expect(within(rowOf('Wiki')).getByText('Confidential')).toBeTruthy()
  expect(within(rowOf('Wiki')).getByText('family')).toBeTruthy()
  expect(within(rowOf('Wiki')).getByText('c-wiki')).toBeTruthy()
  expect(within(rowOf('Phone app')).getByText('Public')).toBeTruthy()
  expect(within(rowOf('Phone app')).getByText('Everyone')).toBeTruthy()
  expect(within(rowOf('Wiki')).getByRole('button', { name: 'Copy client ID of Wiki' })).toBeTruthy()
})

test('shows an empty state with an add button', async () => {
  clients = []
  renderApps()
  expect(await screen.findByText(/No apps yet/)).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Add an app' }))
  expect(await screen.findByRole('form', { name: 'Add app' })).toBeTruthy()
})

async function openAdd() {
  renderApps()
  await screen.findByText('Wiki')
  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Add app' }))
  return screen.findByRole('form', { name: 'Add app' })
}

test('a public app forces PKCE on and sends no secret panel', async () => {
  const form = await openAdd()
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Mobile' } })
  fireEvent.change(within(form).getByLabelText('Redirect addresses'), { target: { value: 'com.example.app:/callback' } })
  fireEvent.click(within(form).getByRole('switch', { name: 'Public app' }))
  const pkce = within(form).getByRole('switch', { name: 'Require PKCE' })
  expect(pkce.getAttribute('aria-checked')).toBe('true')
  expect((pkce as HTMLButtonElement).disabled).toBe(true)
  fireEvent.click(within(form).getByRole('button', { name: 'Add app' }))
  await waitFor(() => expect(sent('POST /api/v1/admin/oidc/clients')).toHaveLength(1))
  expect(sent('POST /api/v1/admin/oidc/clients')[0]!.body).toMatchObject({
    name: 'Mobile', redirect_uris: ['com.example.app:/callback'], is_public: true, require_pkce: true, access_token_ttl_s: 3600, refresh_token_ttl_s: 2592000,
  })
  await waitFor(() => expect(screen.queryByRole('form', { name: 'Add app' })).toBeNull())
  expect(screen.queryByText(/shows it only once/)).toBeNull()
})

test('a confidential app shows its secret once', async () => {
  const form = await openAdd()
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Grafana' } })
  fireEvent.change(within(form).getByLabelText('Redirect addresses'), { target: { value: 'https://g.example.com/cb\nhttps://g2.example.com/cb' } })
  fireEvent.click(within(form).getByRole('switch', { name: 'family' }))
  fireEvent.click(within(form).getByRole('button', { name: 'Add app' }))
  const dialog = await screen.findByRole('alertdialog')
  expect(dialog.textContent).toContain('Copy the secret now. kownip shows it only once.')
  expect(within(dialog).getByLabelText('Secret').textContent).toBe('sekret-value-1')
  expect(within(dialog).getByLabelText('Client ID').textContent).toBe('c-new')
  expect(sent('POST /api/v1/admin/oidc/clients')[0]!.body).toMatchObject({ redirect_uris: ['https://g.example.com/cb', 'https://g2.example.com/cb'], role_ids: ['r-family'] })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
  expect(screen.queryByText('sekret-value-1')).toBeNull()
})

test('shows the refusal of a field beside the field it names', async () => {
  createRefusal = refuse(400, 'invalid_client_field', { field: 'redirect_uris' }, 'redirect_uris: http needs allow_http_redirects')
  const form = await openAdd()
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Bad' } })
  fireEvent.change(within(form).getByLabelText('Redirect addresses'), { target: { value: 'http://x.example.com/cb' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Add app' }))
  const text = await within(form).findByText('redirect_uris: http needs allow_http_redirects')
  expect(text.closest('.field')!.querySelector('textarea')).toBe(within(form).getByLabelText('Redirect addresses'))
  expect(within(form).getByLabelText('Redirect addresses').getAttribute('aria-invalid')).toBe('true')
})

test('checks the lifetime bounds before asking the server', async () => {
  const form = await openAdd()
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'App' } })
  fireEvent.change(within(form).getByLabelText('Redirect addresses'), { target: { value: 'https://a.example.com/cb' } })
  fireEvent.change(within(form).getByLabelText('Access token lifetime'), { target: { value: '48' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Add app' }))
  expect((await within(form).findAllByRole('alert'))[0]!.textContent).toBe('Use a time from 1 minute to 1 day.')
  expect(sent('POST /api/v1/admin/oidc/clients')).toHaveLength(0)
})

async function openEdit(name = 'Wiki') {
  renderApps()
  await screen.findByText(name)
  fireEvent.click(within(rowOf(name)).getByText(name))
  return screen.findByRole('form', { name: `Edit ${name}` })
}

test('edits an app and sends every field in a PUT', async () => {
  const form = await openEdit()
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Wiki 2' } })
  fireEvent.click(within(form).getByRole('switch', { name: 'Skip the consent screen' }))
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(sent('PUT /api/v1/admin/oidc/clients/c-wiki')).toHaveLength(1))
  expect(sent('PUT /api/v1/admin/oidc/clients/c-wiki')[0]!.body).toEqual({
    name: 'Wiki 2', redirect_uris: ['https://wiki.example.com/cb'], post_logout_redirect_uris: [], is_public: false, require_pkce: false,
    skip_consent: true, allow_http_redirects: false, access_token_ttl_s: 3600, refresh_token_ttl_s: 2592000, role_ids: ['r-family'],
  })
})

test('deletes an app after a confirm', async () => {
  await openEdit()
  fireEvent.click(screen.getByRole('button', { name: 'Delete Wiki' }))
  const dialog = await screen.findByRole('alertdialog')
  expect(dialog.textContent).toContain('signs everyone out')
  expect(sent('DELETE /api/v1/admin/oidc/clients/c-wiki')).toHaveLength(0)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(sent('DELETE /api/v1/admin/oidc/clients/c-wiki')).toHaveLength(1))
})

test('adds a secret and shows it once, then deletes one after a confirm', async () => {
  await openEdit()
  const section = await screen.findByRole('region', { name: 'Secrets' })
  expect(await within(section).findByText('abcd…')).toBeTruthy()
  expect(within(section).getByText(/Never used/)).toBeTruthy()
  fireEvent.click(within(section).getByRole('button', { name: 'Add a secret' }))
  const dialog = await screen.findByRole('alertdialog')
  expect(within(dialog).getByLabelText('Secret').textContent).toBe('second-secret-2')
  fireEvent.click(within(dialog).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
  expect(screen.queryByText('second-secret-2')).toBeNull()

  fireEvent.click(await within(section).findByRole('button', { name: 'Delete secret abcd' }))
  const ask = await screen.findByRole('alertdialog')
  expect(sent('DELETE /api/v1/admin/oidc/clients/c-wiki/secrets/s1')).toHaveLength(0)
  fireEvent.click(within(ask).getByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(sent('DELETE /api/v1/admin/oidc/clients/c-wiki/secrets/s1')).toHaveLength(1))
})

test('says plainly when an app has too many secrets', async () => {
  await openEdit()
  const original = globalThis.fetch
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) =>
    String(url).endsWith('/secrets') && init?.method === 'POST' ? refuse(409, 'too_many_secrets') : original(url, init)))
  const section = await screen.findByRole('region', { name: 'Secrets' })
  fireEvent.click(await within(section).findByRole('button', { name: 'Add a secret' }))
  expect((await within(section).findByRole('alert')).textContent).toContain('most secrets it can have')
})

test('a public app has no secrets section list', async () => {
  await openEdit('Phone app')
  const section = await screen.findByRole('region', { name: 'Secrets' })
  expect(within(section).getByText('A public app has no secret.')).toBeTruthy()
})

test('previews the claims of a person and shows the setup values', async () => {
  await openEdit()
  const section = await screen.findByRole('region', { name: 'Claims preview' })
  const picker = await within(section).findByLabelText('Person')
  await within(section).findByRole('option', { name: /Linus/ })
  fireEvent.change(picker, { target: { value: 'u-linus' } })
  expect(await within(section).findByText('Allowed to sign in')).toBeTruthy()
  expect(within(section).getByText('linus@example.com')).toBeTruthy()
  expect(within(section).getByText('["family"]')).toBeTruthy()

  const setup = screen.getByRole('region', { name: 'Setup help' })
  expect(await within(setup).findByText('https://kownip.example.com/.well-known/openid-configuration')).toBeTruthy()
  expect(within(setup).getByText('c-wiki')).toBeTruthy()
  expect(within(setup).getByRole('button', { name: 'Copy discovery url' })).toBeTruthy()
})

test('rotates the signing key only after a confirm', async () => {
  renderApps()
  await screen.findByText('Wiki')
  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Rotate signing key' }))
  const dialog = await screen.findByRole('alertdialog')
  expect(dialog.textContent).toContain('25 hours')
  expect(sent('POST /api/v1/admin/oidc/keys/rotate')).toHaveLength(0)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Rotate key' }))
  await waitFor(() => expect(sent('POST /api/v1/admin/oidc/keys/rotate')).toHaveLength(1))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
})

/* Changes that need a recent sign-in: adding or replacing an app, adding a secret. */

function oldSignIn() {
  const check = withRecentSignInCheck(globalThis.fetch as (url: string, init?: RequestInit) => Promise<Response>, (method, path) =>
    (method === 'POST' && path === '/api/v1/admin/oidc/clients') || (method === 'PUT' && path.startsWith('/api/v1/admin/oidc/clients/'))
    || (method === 'POST' && path.endsWith('/secrets')))
  vi.stubGlobal('fetch', check.fetch)
  return check.state
}

async function fillNewApp() {
  const form = await openAdd()
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Grafana' } })
  fireEvent.change(within(form).getByLabelText('Redirect addresses'), { target: { value: 'https://g.example.com/cb' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Add app' }))
  return form
}

test("adding an app after an old sign-in: Confirm it's you, then the same request again and the secret", async () => {
  const state = oldSignIn()
  await fillNewApp()
  await confirmItsMe()
  const dialog = await screen.findByRole('alertdialog')
  expect(within(dialog).getByLabelText('Secret').textContent).toBe('sekret-value-1')
  expect(state.guardedCalls).toEqual(['POST /api/v1/admin/oidc/clients', 'POST /api/v1/admin/oidc/clients'])
})

test('adding an app after an old sign-in, then Cancel: the form keeps its values and shows no error', async () => {
  const state = oldSignIn()
  const form = await fillNewApp()
  await cancelConfirm()
  expect(within(form).getByLabelText('Name')).toHaveValue('Grafana')
  expect(within(form).getByLabelText('Redirect addresses')).toHaveValue('https://g.example.com/cb')
  expect(within(form).queryByRole('alert')).toBeNull()
  expect(within(form).getByRole('button', { name: 'Add app' })).toBeEnabled()
  expect(state.guardedCalls).toHaveLength(1)
})

test("editing an app after an old sign-in: Cancel keeps the edit, Confirm it's you sends the same PUT", async () => {
  const state = oldSignIn()
  const form = await openEdit()
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Wiki 2' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  await cancelConfirm()
  expect(within(form).getByLabelText('Name')).toHaveValue('Wiki 2')
  expect(sent('PUT /api/v1/admin/oidc/clients/c-wiki')).toHaveLength(0)

  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  await confirmItsMe()
  await waitFor(() => expect(sent('PUT /api/v1/admin/oidc/clients/c-wiki')).toHaveLength(1))
  expect(sent('PUT /api/v1/admin/oidc/clients/c-wiki')[0]!.body).toMatchObject({ name: 'Wiki 2' })
  expect(state.guardedCalls).toHaveLength(3)
})

test("adding a secret after an old sign-in: Cancel adds nothing, Confirm it's you shows the new secret", async () => {
  const state = oldSignIn()
  await openEdit()
  const section = await screen.findByRole('region', { name: 'Secrets' })
  fireEvent.click(await within(section).findByRole('button', { name: 'Add a secret' }))
  await cancelConfirm()
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(within(section).queryByRole('alert')).toBeNull()

  fireEvent.click(within(section).getByRole('button', { name: 'Add a secret' }))
  await confirmItsMe()
  const dialog = await screen.findByRole('alertdialog')
  expect(within(dialog).getByLabelText('Secret').textContent).toBe('second-secret-2')
  expect(state.guardedCalls).toEqual(['POST /api/v1/admin/oidc/clients/c-wiki/secrets', 'POST /api/v1/admin/oidc/clients/c-wiki/secrets', 'POST /api/v1/admin/oidc/clients/c-wiki/secrets'])
})
