import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ImportLibrariesDrawer } from './ImportLibrariesDrawer'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

const candidate = (name: string, extra: object = {}) => ({
  name, root_path: `/mnt/media/${name}`, kind: 'movies', confidence: 'high', reason: `${name} looks right`,
  existing_library: null, recommended: true, ...extra,
})

function stub(onImport: (body: unknown) => Response = () => json({ results: [] })) {
  const calls: { method: string; url: string; body?: unknown }[] = []
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) : undefined
    calls.push({ method, url: String(url), body })
    const path = String(url).split('?')[0] ?? ''
    if (path === '/api/v1/admin/fs') {
      return json({
        path: '/mnt/media', parent: '/mnt', truncated: false,
        entries: [{ name: 'tv', path: '/mnt/media/tv' }],
      })
    }
    if (path === '/api/v1/libraries/import/preview') {
      return json({
        path: '/mnt/media', truncated: false,
        items: [
          candidate('movies'),
          candidate('tv', { kind: 'shows' }),
          candidate('lost+found', { kind: null, confidence: undefined, recommended: false, note: 'no video files found' }),
        ],
      })
    }
    if (path === '/api/v1/libraries/import') return onImport(body)
    if (/\/scan$/.test(path)) return json({ id: 'job', kind: 'scan', state: 'queued' }, 202)
    return json({ error: { code: 'not_found', message: 'x' } }, 404)
  }))
  return calls
}

function open() {
  const onImported = vi.fn()
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <ImportLibrariesDrawer onClose={() => {}} onImported={onImported} />
    </QueryClientProvider>,
  )
  return onImported
}

async function pickFolder() {
  fireEvent.click(await screen.findByRole('button', { name: 'Use this folder' }))
  await screen.findByRole('checkbox', { name: 'Add movies' })
}

test('offers the folders, pre-selects the recommended ones with their guessed kinds', async () => {
  stub()
  open()
  await pickFolder()
  expect(screen.getByRole('checkbox', { name: 'Add movies' })).toBeChecked()
  expect(screen.getByRole('checkbox', { name: 'Add tv' })).toBeChecked()
  expect(screen.getByRole('checkbox', { name: 'Add lost+found' })).not.toBeChecked()
  expect(screen.getByRole('combobox', { name: 'Kind for tv' })).toHaveValue('shows')
  expect(screen.getByRole('combobox', { name: 'Kind for movies' })).toHaveValue('movies')
  expect(screen.getByRole('button', { name: 'Add 2 libraries' })).toBeEnabled()
})

test('imports the selected folders with the renamed names and starts their scans', async () => {
  const calls = stub((body) => {
    const items = (body as { items: { name: string; root_path: string }[] }).items
    return json({
      results: items.map((it, i) => ({
        name: it.name, root_path: it.root_path, status: 'created',
        library: { id: `lib-${i}`, name: it.name, kind: 'movies', storage_type: 'local', root_path: it.root_path, scan_interval_s: 21600, created_at: '2026-01-01T00:00:00Z' },
      })),
    })
  })
  const onImported = open()
  await pickFolder()
  fireEvent.change(screen.getByRole('textbox', { name: 'Name for tv' }), { target: { value: 'TV Shows' } })
  fireEvent.click(screen.getByRole('checkbox', { name: 'Add movies' }))
  fireEvent.click(screen.getByRole('button', { name: 'Add 1 library' }))

  await screen.findByText('Added 1 library')
  const post = calls.find((c) => c.method === 'POST' && c.url.endsWith('/libraries/import'))
  expect(post?.body).toEqual({
    scan_interval_s: 21600,
    items: [{ name: 'TV Shows', kind: 'shows', root_path: '/mnt/media/tv' }],
  })
  await waitFor(() => expect(calls.some((c) => c.url === '/api/v1/libraries/lib-0/scan')).toBe(true))
  expect(onImported).toHaveBeenCalledWith(1)
})

test('lists folders that already exist or failed instead of hiding them', async () => {
  stub(() => json({
    results: [
      { name: 'movies', root_path: '/mnt/media/movies', status: 'exists', error: { code: 'library_exists', message: 'x' } },
      { name: 'tv', root_path: '/mnt/media/tv', status: 'failed', error: { code: 'invalid_root_path', message: 'not a folder' } },
    ],
  }))
  open()
  await pickFolder()
  fireEvent.click(screen.getByRole('button', { name: 'Add 2 libraries' }))
  await screen.findByText('Added 0 libraries')
  const list = screen.getByRole('list')
  expect(within(list).getByText('Another library already uses this folder.')).toBeInTheDocument()
  expect(within(list).getByText('not a folder')).toBeInTheDocument()
})

test('turning detection off gives every row the chosen kind', async () => {
  stub()
  open()
  await pickFolder()
  fireEvent.click(screen.getByRole('checkbox', { name: /Detect movies or shows/ }))
  fireEvent.change(screen.getByRole('combobox', { name: 'Kind for every library' }), { target: { value: 'shows' } })
  expect(screen.getByRole('combobox', { name: 'Kind for movies' })).toHaveValue('shows')
})
