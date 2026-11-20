import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'

type Limits = { min: number; preferred: number | null; max: number | null }
interface FakeQuality { key: string; name: string; limits: Limits; defaults: Limits; customized: boolean }
interface FakeProfile { id: string; name: string; items: unknown[]; cutoff: number; upgrade_allowed: boolean; formats: unknown; created_at: string; updated_at: string }

const quality = (key: string, name: string, limits: Limits): FakeQuality => ({ key, name, limits, defaults: limits, customized: false })

/** moss's quality routes, in memory, with the refusals the real ones make. */
function fakeServer() {
  let qualities = [
    quality('sdtv', 'SDTV', { min: 2, preferred: 10, max: 40 }),
    quality('webdl-720p', 'WEBDL-720p', { min: 3, preferred: 15, max: 60 }),
    quality('webdl-1080p', 'WEBDL-1080p', { min: 4, preferred: 30, max: 120 }),
    quality('remux-2160p', 'Remux-2160p', { min: 50, preferred: 250, max: null }),
  ]
  let profiles: FakeProfile[] = [{
    id: 'p-hd', name: 'HD', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', cutoff: 1, upgrade_allowed: true, formats: { min: 0, cutoff: 0, min_upgrade: 1 },
    items: [{ qualities: ['sdtv'], allowed: false }, { qualities: ['webdl-1080p'], allowed: true }, { qualities: ['remux-2160p'], allowed: true }],
  }]
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  const refuse = (status: number, code: string, details?: unknown) => json(status, { error: { code, message: code, ...(details ? { details } : {}) } })

  const fetcher = vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.split('?')[0]!
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) : {}
    if (path === '/api/v1/admin/qualities') return json(200, { items: qualities })
    const q = path.match(/^\/api\/v1\/admin\/qualities\/([^/]+)$/)
    if (q) {
      const found = qualities.find((x) => x.key === q[1])
      if (!found) return refuse(404, 'not_found')
      if (method === 'PUT') {
        const next = { ...found, limits: body, customized: JSON.stringify(body) !== JSON.stringify(found.defaults) }
        qualities = qualities.map((x) => (x.key === found.key ? next : x))
        return json(200, next)
      }
      qualities = qualities.map((x) => (x.key === found.key ? { ...x, limits: x.defaults, customized: false } : x))
      return new Response(null, { status: 204 })
    }
    if (path === '/api/v1/admin/quality-profiles' && method === 'GET') return json(200, { items: profiles })
    if (path === '/api/v1/admin/quality-profiles' && method === 'POST') {
      if (profiles.some((p) => p.name.toLowerCase() === body.name.toLowerCase())) return refuse(409, 'profile_name_taken', { field: 'name' })
      const made = { ...body, id: `p-${profiles.length}`, created_at: '2026-01-02T00:00:00Z', updated_at: '2026-01-02T00:00:00Z' }
      profiles = [...profiles, made]
      return json(201, made)
    }
    const p = path.match(/^\/api\/v1\/admin\/quality-profiles\/([^/]+)$/)
    if (p) {
      const found = profiles.find((x) => x.id === p[1])
      if (!found) return refuse(404, 'not_found')
      if (method === 'PUT') {
        const next = { ...found, ...body }
        profiles = profiles.map((x) => (x.id === found.id ? next : x))
        return json(200, next)
      }
      if (method === 'DELETE') {
        profiles = profiles.filter((x) => x.id !== found.id)
        return new Response(null, { status: 204 })
      }
      return json(200, found)
    }
    return json(404, {})
  })
  return { fetcher, profiles: () => profiles, qualities: () => qualities }
}

let server: ReturnType<typeof fakeServer>
beforeEach(() => {
  localStorage.clear()
  server = fakeServer()
  vi.stubGlobal('fetch', server.fetcher)
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function renderPage(area?: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[adminPath(`/acquisition${area ? `?area=${area}` : ''}`)]}>
          <PagesMount />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test('lists each profile with a plain line about what it does', async () => {
  renderPage()
  const list = await screen.findByRole('list', { name: 'Quality profiles' })
  expect(within(list).getByText('HD')).toBeTruthy()
  expect(within(list).getByText('Takes 2 qualities, up to Remux-2160p. Replaces a file with a better quality until it reaches WEBDL-1080p, then with a repack or a better format.')).toBeTruthy()
})

test('adding a profile starts from every quality and saves it worst first', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: /Add profile/ }))
  const form = await screen.findByRole('form', { name: 'Add quality profile' })

  // An empty name is caught here, before any request.
  fireEvent.click(within(form).getByRole('button', { name: 'Add profile' }))
  expect((await within(form).findByRole('alert')).textContent).toBe('Give the profile a name.')
  expect(server.profiles()).toHaveLength(1)

  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Anything' } })
  fireEvent.click(within(form).getByRole('checkbox', { name: 'Allow SDTV' }))
  fireEvent.click(within(form).getByRole('button', { name: 'Add profile' }))
  await waitFor(() => expect(server.profiles()).toHaveLength(2))

  const made = server.profiles()[1]!
  expect(made.name).toBe('Anything')
  expect((made.items as { qualities: string[] }[])[0]!.qualities).toEqual(['sdtv'])
  expect(made.items).toHaveLength(4)
  expect(made.items[0]).toMatchObject({ allowed: true })
  expect(within(await screen.findByRole('list', { name: 'Quality profiles' })).getByText('Anything')).toBeTruthy()
})

test('a name another profile has shows beside the Name field', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: /Add profile/ }))
  const form = await screen.findByRole('form', { name: 'Add quality profile' })
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'hd' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Add profile' }))
  expect(await within(form).findByText('Another profile has that name.')).toBeTruthy()
  expect(server.profiles()).toHaveLength(1)
})

test('editing keeps the order moss stores: refusing the cutoff moves it, moving an item moves it', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  expect(within(form).getByRole('radio', { name: 'Cutoff: WEBDL-1080p' })).toHaveProperty('checked', true)

  fireEvent.click(within(form).getByRole('button', { name: 'Move WEBDL-1080p up' }))
  fireEvent.click(within(form).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(server.profiles()[0]!.items.map((i) => (i as { qualities: string[] }).qualities[0])).toEqual(['sdtv', 'remux-2160p', 'webdl-1080p']))
  // The cutoff stays on WEBDL-1080p: it is now the last (best) item.
  expect(server.profiles()[0]!.cutoff).toBe(2)
})

test('deleting a profile asks first and names it', async () => {
  renderPage()
  await screen.findByRole('list', { name: 'Quality profiles' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit HD' }))
  const form = await screen.findByRole('form', { name: 'Edit HD' })
  fireEvent.click(screen.getByRole('button', { name: 'Delete HD' }))
  expect(server.profiles()).toHaveLength(1)
  const dialog = await screen.findByRole('alertdialog', { name: 'Delete HD?' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(server.profiles()).toHaveLength(0))
  expect(form.isConnected).toBe(false)
})

test('sizes list the best quality first and save a field when focus leaves the row', async () => {
  renderPage('sizes')
  const list = await screen.findByRole('list', { name: 'File size limits' })
  const titles = within(list).getAllByText(/^(SDTV|WEBDL-720p|WEBDL-1080p|Remux-2160p)$/).map((e) => e.textContent)
  expect(titles).toEqual(['Remux-2160p', 'WEBDL-1080p', 'WEBDL-720p', 'SDTV'])

  const row = within(list).getByText('WEBDL-1080p').closest('li')!
  const max = within(row).getByLabelText('Maximum')
  fireEvent.change(max, { target: { value: '90' } })
  expect(server.qualities()[2]!.limits.max).toBe(120)
  fireEvent.blur(max)
  await waitFor(() => expect(server.qualities()[2]!.limits.max).toBe(90))
  expect(await within(row).findByText('Saved')).toBeTruthy()
  expect(within(row).getByRole('button', { name: 'Reset WEBDL-1080p to default' })).toHaveProperty('disabled', false)
})

test('a wrong size stays in the field with the reason and sends nothing', async () => {
  renderPage('sizes')
  const list = await screen.findByRole('list', { name: 'File size limits' })
  const row = within(list).getByText('WEBDL-1080p').closest('li')!
  const min = within(row).getByLabelText('Minimum')
  fireEvent.change(min, { target: { value: '500' } })
  fireEvent.blur(min)
  expect((await within(row).findByRole('alert')).textContent).toBe('The minimum is above the preferred size.')
  expect((min as HTMLInputElement).value).toBe('500')
  expect(server.qualities()[2]!.limits.min).toBe(4)
})

test('resetting a size puts the default back', async () => {
  renderPage('sizes')
  const list = await screen.findByRole('list', { name: 'File size limits' })
  const row = within(list).getByText('SDTV').closest('li')!
  const max = within(row).getByLabelText('Maximum')
  fireEvent.change(max, { target: { value: '25' } })
  fireEvent.blur(max)
  await waitFor(() => expect(server.qualities()[0]!.customized).toBe(true))
  fireEvent.click(await within(row).findByRole('button', { name: 'Reset SDTV to default' }))
  await waitFor(() => expect(server.qualities()[0]!.customized).toBe(false))
  await waitFor(() => expect((within(row).getByLabelText('Maximum') as HTMLInputElement).value).toBe('40'))
})

test('a load failure says so and offers Retry', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => new Response('{}', { status: 500 })))
  renderPage()
  expect((await screen.findByRole('alert')).textContent).toMatch(/Couldn't load quality profiles/)
  expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
})
