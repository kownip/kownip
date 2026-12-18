import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router'
import { ToastProvider } from '@kow/shared'
import { AdminPages } from '../AdminRoutes'
import { adminPath } from '../router'
import { emptyAnswer } from '../testEmptyAnswer'
import { acquisitionClient } from '../../testAcquisition'

/* The Security page: Sign-in (the rows that were Settings → Sign-in), Apps and Access keys, one route per tab. */

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const setting = (over: Record<string, unknown>) => ({
  type: 'string', source: 'default', writable: true, restart_required: false, description: 'A setting.', advanced: false, ...over,
})

let items: Record<string, unknown>[]
let patches: unknown[]
let config: () => Response

beforeEach(() => {
  localStorage.clear()
  Element.prototype.scrollIntoView = vi.fn()
  patches = []
  items = [
    setting({ key: 'KOWNIP_SERVER_PUBLIC_URL', value: '' }),
    setting({ key: 'KOWNIP_ACCOUNTS_SIGNIN_METHODS', type: 'enum', value: 'both', options: ['both', 'password', 'passkey'] }),
    setting({ key: 'KOWNIP_SERVER_NAME', value: 'Den' }),
  ]
  config = () => json({ items })
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    const path = url.split('?')[0]!
    if (path === '/api/v1/admin/config') {
      if (init?.method === 'PATCH') {
        const body = JSON.parse(String(init.body)) as Record<string, unknown>
        patches.push(body)
        items = items.map((s) => (String(s.key) in body ? { ...s, value: body[String(s.key)], source: 'stored' } : s))
      }
      return config()
    }
    if (path === '/api/v1/server') return json({ name: 'Den', version: 'dev', spec_version: '1', signin: { methods: ['password', 'passkey'] }, oidc_provider: true, acquisition: true })
    return json(emptyAnswer(url))
  }))
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

/** Renders the portal at `path`; `at.where` follows the address. */
function mount(path: string) {
  const at = { where: '' }
  function Where() {
    const l = useLocation()
    at.where = `${l.pathname}${l.search}`
    return null
  }
  render(
    <QueryClientProvider client={acquisitionClient({ defaultOptions: { queries: { retry: false } } })}>
      <ToastProvider>
        <MemoryRouter initialEntries={[adminPath(path)]}>
          <Routes>
            <Route path="admin/*" element={<><AdminPages /><Where /></>} />
          </Routes>
        </MemoryRouter>
      </ToastProvider>
    </QueryClientProvider>,
  )
  return at
}

const tabs = () => screen.getByRole('tablist', { name: 'Security areas' })

test('Security has the Sign-in, Apps and Access keys tabs, and Sign-in holds the sign-in rows and the status', async () => {
  mount('/security/signin')
  expect(screen.getByRole('heading', { level: 1, name: 'Security' })).toBeInTheDocument()
  await screen.findByRole('textbox', { name: 'Public URL' })
  expect(within(tabs()).getAllByRole('tab').map((t) => t.textContent)).toEqual(['Sign-in', 'Apps', 'Access keys'])
  expect(within(tabs()).getByRole('tab', { name: 'Sign-in' })).toHaveAttribute('aria-selected', 'true')
  expect(screen.getByRole('list', { name: 'Sign-in status' })).toBeInTheDocument()
  expect(screen.getByRole('heading', { name: 'Sign-in providers' })).toBeInTheDocument()
  // The status's link to the apps opens the Apps tab.
  expect(screen.getByRole('link', { name: 'Apps' })).toHaveAttribute('href', adminPath('/security/apps'))
  // A server setting of another page is not here.
  expect(screen.queryByText('Server Name')).toBeNull()
})

test('a Sign-in row saves itself', async () => {
  mount('/security/signin')
  const field = await screen.findByRole('textbox', { name: 'Public URL' })
  fireEvent.change(field, { target: { value: 'https://media.example.com' } })
  fireEvent.blur(field)
  await waitFor(() => expect(patches).toEqual([{ KOWNIP_SERVER_PUBLIC_URL: 'https://media.example.com' }]))
})

test('choosing a tab opens its route', async () => {
  const at = mount('/security/signin')
  await screen.findByRole('textbox', { name: 'Public URL' })
  fireEvent.click(within(tabs()).getByRole('tab', { name: 'Access keys' }))
  await waitFor(() => expect(at.where).toBe(adminPath('/security/keys')))
  expect(await screen.findByRole('toolbar', { name: 'Access key actions' })).toBeInTheDocument()
  fireEvent.click(within(tabs()).getByRole('tab', { name: 'Apps' }))
  await waitFor(() => expect(at.where).toBe(adminPath('/security/apps')))
  expect(await screen.findByRole('toolbar', { name: 'App actions' })).toBeInTheDocument()
})

test('the Apps and Access keys tabs do not wait for the settings list', async () => {
  config = () => json({ error: { code: 'internal', message: 'down' } }, 500)
  mount('/security/apps')
  expect(await screen.findByRole('toolbar', { name: 'App actions' })).toBeInTheDocument()
  expect(within(tabs()).getByRole('tab', { name: 'Apps' })).toHaveAttribute('aria-selected', 'true')
  expect(screen.queryByText("Couldn't load the settings")).toBeNull()
})

test('Settings has no Sign-in tab', async () => {
  mount('/settings')
  const strip = await screen.findByRole('tablist', { name: 'Settings areas' })
  expect(within(strip).getByRole('tab', { name: 'General' })).toBeInTheDocument()
  expect(within(strip).queryByRole('tab', { name: 'Sign-in' })).toBeNull()
  expect(screen.queryByRole('textbox', { name: 'Public URL' })).toBeNull()
})

test('a link from search to a sign-in setting opens the Sign-in tab and points at the row', async () => {
  const at = mount('/settings?setting=admin.settings.server.public_url')
  expect(await screen.findByRole('dialog', { name: 'Setting: Public URL' })).toBeInTheDocument()
  expect(at.where).toBe(adminPath('/security/signin?setting=admin.settings.server.public_url'))
  expect(document.querySelector('[data-setting="KOWNIP_SERVER_PUBLIC_URL"][data-spot-target]')).toBeTruthy()
})
