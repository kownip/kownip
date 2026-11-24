import { useState } from 'react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ToastProvider } from '@kow/shared'
import { Passkeys } from './Passkeys'

const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })
const err = (status: number, code: string, message = code) => json(status, { error: { code, message } })
const key = (id: string, name: string, last: string | null = null) => ({ id, name, created_at: '2026-03-02T10:00:00Z', last_used_at: last, backup_eligible: true, backup_state: false })

let routes: Record<string, (body: unknown) => Response>
let calls: { key: string; body: unknown }[]
let hasPassword = true

function mock(passkeys = true) {
  calls = []
  routes = {
    'GET /api/v1/server': () => json(200, { name: '', version: 'dev', spec_version: '1', signin: { methods: passkeys ? ['passkey', 'password'] : ['password'], artwork: 'forest' }, oidc_provider: false }),
    'GET /api/v1/me/passkeys': () => json(200, { items: [key('p1', 'Work laptop', '2026-03-05T10:00:00Z'), key('p2', 'Phone')], has_password: hasPassword }),
  }
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const k = `${init?.method ?? 'GET'} ${url}`
    const body = init?.body ? JSON.parse(String(init.body)) : undefined
    calls.push({ key: k, body })
    return routes[k]?.(body) ?? err(404, 'not_found')
  }))
}

function view() {
  const onGone = vi.fn()
  function Host() {
    const [has, setHas] = useState(true)
    return (
      <>
        <Passkeys hasPassword={has} onHasPassword={(v) => { setHas(v); if (!v) onGone() }} />
        {has && <button type="button">Change password</button>}
      </>
    )
  }
  const out = render(
    <QueryClientProvider client={new QueryClient()}>
      <ToastProvider><Host /></ToastProvider>
    </QueryClientProvider>,
  )
  return { ...out, onGone }
}

const create = vi.fn()
beforeEach(() => {
  hasPassword = true
  mock()
  vi.stubGlobal('PublicKeyCredential', function () {})
  create.mockReset().mockResolvedValue({ toJSON: () => ({ id: 'new-cred' }) })
  vi.stubGlobal('navigator', { credentials: { create } })
  routes['POST /api/v1/auth/passkeys/register/start'] = () => json(200, { ceremony_id: 'c1', options: { publicKey: { challenge: 'AQI', user: { id: 'AQ' } } } })
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('lists each passkey with its dates', async () => {
  view()
  expect(await screen.findByText('Work laptop')).toBeInTheDocument()
  expect(screen.getByText(/Added .*2026 · Last used .*2026/)).toBeInTheDocument()
  expect(screen.getByText(/Added .*2026 · Never used/)).toBeInTheDocument()
})

test('says passkeys are off when the server has them off', async () => {
  mock(false)
  view()
  expect(await screen.findByText(/Passkeys are off on this server/)).toBeInTheDocument()
  expect(screen.getByText(/Ask an admin to turn them on/)).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: /Add/ })).toBeNull()
  expect(calls.map((c) => c.key)).not.toContain('GET /api/v1/me/passkeys')
})

test('adds a passkey with the given name, adds the row and toasts', async () => {
  routes['POST /api/v1/auth/passkeys/register/finish'] = (body) => json(201, key('p3', (body as { name: string }).name))
  view()
  fireEvent.change(await screen.findByLabelText('Name (optional)'), { target: { value: 'Tablet' } })
  fireEvent.click(screen.getByRole('button', { name: 'Add a passkey' }))
  expect(await screen.findByText('Tablet')).toBeInTheDocument()
  expect(calls.find((c) => c.key === 'POST /api/v1/auth/passkeys/register/finish')?.body).toEqual({ ceremony_id: 'c1', name: 'Tablet', credential: { id: 'new-cred' } })
  expect(await screen.findByText('Passkey added')).toBeInTheDocument()
})

test('a device that already has a passkey is told so', async () => {
  routes['POST /api/v1/auth/passkeys/register/finish'] = () => err(409, 'passkey_exists')
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Add a passkey' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('This device already has a passkey for your account.')
})

test('closing the browser prompt is quiet', async () => {
  create.mockRejectedValue(new DOMException('closed', 'NotAllowedError'))
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Add a passkey' }))
  await waitFor(() => expect(create).toHaveBeenCalled())
  await new Promise((r) => setTimeout(r))
  expect(screen.queryByRole('alert')).toBeNull()
  expect(calls.map((c) => c.key)).not.toContain('POST /api/v1/auth/passkeys/register/finish')
})

test('renames inline, and shows the server message for a bad name', async () => {
  routes['PATCH /api/v1/me/passkeys/p2'] = (body) => {
    const name = (body as { name: string }).name
    return name.length > 5 ? err(400, 'invalid_passkey_name', 'The passkey name must be 1 to 64 characters.') : json(200, key('p2', name))
  }
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Rename Phone' }))
  const field = screen.getByLabelText('Passkey name')
  fireEvent.change(field, { target: { value: 'Too long name' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('The passkey name must be 1 to 64 characters.')
  fireEvent.change(screen.getByLabelText('Passkey name'), { target: { value: 'Cell' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  expect(await screen.findByText('Cell')).toBeInTheDocument()
  expect(screen.queryByLabelText('Passkey name')).toBeNull()
})

test('removing asks first, then deletes the row', async () => {
  routes['DELETE /api/v1/me/passkeys/p2'] = () => json(204)
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Remove Phone' }))
  fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Remove' }))
  await waitFor(() => expect(screen.queryByText('Phone')).toBeNull())
  expect(await screen.findByText('Passkey removed')).toBeInTheDocument()
})

test('the last way to sign in cannot be removed: the row stays and the reason shows', async () => {
  routes['DELETE /api/v1/me/passkeys/p2'] = () => err(409, 'last_sign_in_method')
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Remove Phone' }))
  fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Remove' }))
  expect(await screen.findByRole('alert')).toHaveTextContent("You can't remove your last way to sign in. Add another passkey or keep your password.")
  expect(screen.getByText('Phone')).toBeInTheDocument()
})

test('Stop using a password warns, then removes it', async () => {
  routes['DELETE /api/v1/auth/password'] = () => json(204)
  const { onGone } = view()
  fireEvent.click(await screen.findByRole('button', { name: 'Stop using a password' }))
  const dialog = await screen.findByRole('alertdialog')
  expect(dialog).toHaveTextContent('You will sign in only with passkeys.')
  fireEvent.click(within(dialog).getByRole('button', { name: 'Remove password' }))
  await waitFor(() => expect(onGone).toHaveBeenCalled())
})

test('Stop using a password is not offered without a passkey', async () => {
  routes['GET /api/v1/me/passkeys'] = () => json(200, { items: [], has_password: true })
  view()
  expect(await screen.findByText('You have no passkeys.')).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Stop using a password' })).toBeNull()
})

test('a user without a password sees neither Change password nor Stop using a password', async () => {
  hasPassword = false
  view()
  expect(await screen.findByText('You have no password. You sign in with a passkey.')).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Stop using a password' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Change password' })).toBeNull()
})

test('a user with a password and a passkey sees both', async () => {
  view()
  expect(await screen.findByRole('button', { name: 'Stop using a password' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Change password' })).toBeInTheDocument()
})

test('removing the password hides both', async () => {
  routes['DELETE /api/v1/auth/password'] = () => json(204)
  view()
  fireEvent.click(await screen.findByRole('button', { name: 'Stop using a password' }))
  fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Remove password' }))
  expect(await screen.findByText('You have no password. You sign in with a passkey.')).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Change password' })).toBeNull()
})
