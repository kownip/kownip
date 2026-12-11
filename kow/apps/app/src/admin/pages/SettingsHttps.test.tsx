import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { ToastProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

const setting = (over: Record<string, unknown>) => ({
  type: 'string', source: 'default', writable: true, restart_required: true, description: 'A setting.', ...over,
})
const httpsRows = (tls = 'false') => [
  setting({ key: 'KOWNIP_SERVER_NAME', value: 'kownip', restart_required: false }),
  setting({ key: 'KOWNIP_SERVER_TLS', type: 'enum', options: ['false', 'true'], value: tls, default: 'false', description: 'Serve HTTPS and HTTP/2 on a port of its own.' }),
  setting({ key: 'KOWNIP_SERVER_TLS_PORT', type: 'integer', value: 8443, default: 8443, minimum: 1, description: 'The HTTPS port.' }),
  setting({ key: 'KOWNIP_SERVER_TLS_CERT', type: 'path', value: '', description: 'The certificate file.' }),
  setting({ key: 'KOWNIP_SERVER_TLS_KEY', type: 'path', value: '', description: 'The key file.' }),
  setting({ key: 'KOWNIP_SERVER_TLS_REDIRECT', type: 'enum', options: ['false', 'true'], value: 'false', default: 'false' }),
]
const certificate = {
  subject: 'CN=media.example.com',
  names: ['media.example.com', '192.168.1.5'],
  expires_at: '2027-03-01T10:00:00Z',
  loaded_at: '2026-12-09T08:30:00Z',
}
const ON = { enabled: true, port: 8443, certificate, load_error: null }
const OFF = { enabled: false, port: null, certificate: null, load_error: null }

let items: Record<string, unknown>[]
let status: unknown
let patched: unknown[]
let refuse: Response | undefined

beforeEach(() => {
  localStorage.clear()
  localStorage.setItem('kow.settings.advanced', '1')
  items = httpsRows()
  status = OFF
  patched = []
  refuse = undefined
})

function mount() {
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0]
    if (path === '/api/v1/admin/server/tls') return json(status)
    if (path === '/api/v1/admin/config' && init?.method === 'PATCH') {
      patched.push(JSON.parse(String(init.body)))
      return refuse ?? json({ items })
    }
    if (path === '/api/v1/admin/config') return json({ items })
    return json({ error: { code: 'not_found', message: 'x' } }, 404)
  }))
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <ToastProvider>
        <MemoryRouter initialEntries={[adminPath('/settings')]}><PagesMount /></MemoryRouter>
      </ToastProvider>
    </QueryClientProvider>,
  )
}

const section = async () => (await screen.findByRole('heading', { name: 'HTTPS' })).closest('section')!

test('the five HTTPS settings sit in their own section, not under Server, and say a restart is needed', async () => {
  mount()
  const https = await section()
  expect(within(https).getByRole('radiogroup', { name: 'HTTPS' })).toBeInTheDocument()
  for (const name of ['HTTPS Port', 'Certificate File', 'Private Key File', 'Redirect HTTP to HTTPS']) expect(within(https).getByText(name)).toBeInTheDocument()
  expect(within(https).getAllByText('Restart needed')).toHaveLength(5)
  const server = screen.getByRole('heading', { name: 'Server' }).closest('section')!
  expect(within(server).queryByText('HTTPS Port')).toBeNull()
})

test('status on: the port, the certificate subject and names, when it expires and when it loaded', async () => {
  status = ON
  mount()
  const https = await section()
  expect(await within(https).findByText(/serves HTTPS and HTTP\/2 on port 8443/)).toBeInTheDocument()
  expect(within(https).getByText('On', { selector: '.pill' })).toBeInTheDocument()
  expect(within(https).getByText('CN=media.example.com')).toBeInTheDocument()
  expect(within(https).getByText('For media.example.com, 192.168.1.5')).toBeInTheDocument()
  expect(within(https).getByText(/^Expires 2027-03-01/)).toBeInTheDocument()
  expect(within(https).getByText(/^Loaded /)).toBeInTheDocument()
  expect(within(https).queryByRole('alert')).toBeNull()
})

test('status off: says plain HTTP only and shows no certificate', async () => {
  mount()
  const https = await section()
  expect(await within(https).findByText(/serves plain HTTP only/)).toBeInTheDocument()
  expect(within(https).getByText('Off', { selector: '.pill' })).toBeInTheDocument()
  expect(within(https).queryByText('Certificate')).toBeNull()
})

test('a load error shows as an error, and says the earlier certificate stays in use', async () => {
  status = { ...ON, load_error: 'KOWNIP_SERVER_TLS_CERT: /etc/ssl/media.pem: no such file' }
  mount()
  const https = await section()
  const alert = await within(https).findByRole('alert')
  expect(alert).toHaveTextContent('KOWNIP_SERVER_TLS_CERT: /etc/ssl/media.pem: no such file')
  expect(alert).toHaveTextContent('kownip keeps using the earlier certificate.')
})

test('turning HTTPS on warns first, and saves only after it is confirmed', async () => {
  mount()
  const https = await section()
  fireEvent.click(within(within(https).getByRole('radiogroup', { name: 'HTTPS' })).getByRole('radio', { name: 'true' }))
  const dialog = await screen.findByRole('alertdialog', { name: 'Turn on HTTPS?' })
  expect(dialog).toHaveTextContent(/browser does not trust the certificate/)
  expect(dialog).toHaveTextContent(/passkeys do not work/)
  expect(patched).toEqual([])
  fireEvent.click(within(dialog).getByRole('button', { name: 'Turn on HTTPS' }))
  await waitFor(() => expect(patched).toEqual([{ KOWNIP_SERVER_TLS: 'true' }]))
})

test('cancelling the warning saves nothing', async () => {
  mount()
  const https = await section()
  fireEvent.click(within(within(https).getByRole('radiogroup', { name: 'HTTPS' })).getByRole('radio', { name: 'true' }))
  fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Cancel' }))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
  expect(patched).toEqual([])
})

test('turning HTTPS off, or changing another HTTPS setting, does not warn', async () => {
  items = httpsRows('true')
  status = ON
  mount()
  const https = await section()
  const port = within(https).getByRole('textbox', { name: 'HTTPS Port' })
  fireEvent.change(port, { target: { value: '9443' } })
  fireEvent.blur(port)
  await waitFor(() => expect(patched).toEqual([{ KOWNIP_SERVER_TLS_PORT: 9443 }]))
  const off = within(within(https).getByRole('radiogroup', { name: 'HTTPS' })).getByRole('radio', { name: 'false' })
  fireEvent.click(off)
  await waitFor(() => expect(patched).toHaveLength(2))
  expect(screen.queryByRole('alertdialog')).toBeNull()
})

test("a refused save (400 invalid_value) shows the server's reason on the row", async () => {
  refuse = json({ error: { code: 'invalid_value', message: 'no', details: { key: 'KOWNIP_SERVER_TLS_PORT', reason: 'port 80 is the HTTP port' } } }, 400)
  mount()
  const https = await section()
  const port = within(https).getByRole('textbox', { name: 'HTTPS Port' })
  fireEvent.change(port, { target: { value: '80' } })
  fireEvent.blur(port)
  expect(await within(https).findByText('port 80 is the HTTP port')).toBeInTheDocument()
})
