import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AdminPages } from './AdminRoutes'
import { adminPath } from './router'
import { emptyAnswer } from './testEmptyAnswer'
import { acquisitionClient } from '../testAcquisition'

/** The pages as the app mounts them, at admin/*; `path` is the page's own path ('/library'). */
function renderAt(path: string, client = acquisitionClient({ defaultOptions: { queries: { retry: false } } })) {
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath(path)]}>
        <Routes>
          <Route path="admin/*" element={<AdminPages />} />
          <Route path="more/system" element={<p>System list</p>} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

beforeEach(() => {
  localStorage.clear()
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) => new Response(JSON.stringify(emptyAnswer(String(url))), { status: 200 })))
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const width800 = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: /max-width:\s*(8[0-9]{2}|9[0-9]{2}|\d{4,})px/.test(query), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
const plainClient = () => new QueryClient({ defaultOptions: { queries: { retry: false } } })
const ACQUISITION_ROUTE = /\/(requests|indexers|download|release|grabs|blocklist|quality-profiles|custom-formats|tags)/
const asked = () => vi.mocked(fetch).mock.calls.map(([url]) => String(url))
/** moss answers GET /server with `info`. */
const serverSays = (info: Response | Promise<Response>) => vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) =>
  String(url).endsWith('/api/v1/server') ? info : new Response(JSON.stringify(emptyAnswer(String(url))), { status: 200 })))
const serverInfo = (acquisition: boolean) => new Response(JSON.stringify({ name: '', acquisition }), { status: 200 })

test('the libraries route serves the live page by default', () => {
  renderAt('/library')
  expect(screen.queryByText(/Counts, sizes, queued state and settings are mock data/)).toBeNull()
})

const phoneWidth = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))


test('at phone width the portal\'s own More screen gives way to the app\'s More → System list', async () => {
  phoneWidth()
  renderAt('/more')
  expect(await screen.findByText('System list')).toBeInTheDocument()
})


test('without acquisition the side rail has no Requests, Releases or Download, and moss is asked for none of them', async () => {
  serverSays(serverInfo(false))
  renderAt('/dashboard', plainClient())
  await waitFor(() => expect(asked().some((url) => url.endsWith('/server'))).toBe(true))
  await act(async () => {})
  const nav = within(screen.getByRole('navigation', { name: 'Main' }))
  expect(nav.getByRole('link', { name: 'Users' })).toBeInTheDocument()
  for (const name of ['Requests', 'Releases', 'Download']) expect(nav.queryByRole('link', { name })).toBeNull()
  expect(asked().filter((url) => ACQUISITION_ROUTE.test(url))).toEqual([])
})

test('with acquisition the side rail has Requests, Releases and Download, and moss is asked for the waiting requests', async () => {
  serverSays(serverInfo(true))
  renderAt('/dashboard', plainClient())
  const nav = within(screen.getByRole('navigation', { name: 'Main' }))
  for (const name of ['Requests', 'Releases', 'Download']) expect(await nav.findByRole('link', { name })).toBeInTheDocument()
  await waitFor(() => expect(asked().some((url) => ACQUISITION_ROUTE.test(url))).toBe(true))
})

test.each(['/requests', '/requests/settings', '/releases', '/releases/profiles', '/download', '/download/indexers', '/acquisition'])('without acquisition %s is not found', async (path) => {
  serverSays(serverInfo(false))
  renderAt(path, plainClient())
  expect(await screen.findByRole('heading', { name: 'Not found' })).toBeInTheDocument()
  expect(asked().filter((url) => ACQUISITION_ROUTE.test(url))).toEqual([])
})

test('a page of acquisition opened by its address does not say Not found while moss has not answered', async () => {
  let answer: (info: Response) => void = () => {}
  serverSays(new Promise<Response>((resolve) => { answer = resolve }))
  renderAt('/requests', plainClient())
  await act(async () => {})
  expect(screen.queryByText('Not found')).toBeNull()
  await act(async () => answer(serverInfo(true)))
  expect(await screen.findByRole('heading', { name: 'Requests', level: 1 })).toBeInTheDocument()
})

test('without acquisition the tab bar at 800px has Users and Settings in the place of Requests and Download', () => {
  width800()
  renderAt('/dashboard', plainClient())
  const tabs = [...screen.getByRole('navigation', { name: 'Main' }).querySelectorAll('.side-rail-list > li:not(.secondary):not(.exit):not(.gap) > a')].map((a) => a.getAttribute('aria-label'))
  expect(tabs).toEqual(['Dashboard', 'Library', 'Users', 'Settings', 'More'])
})

test('without acquisition the phone top bar has no Downloads pill', async () => {
  phoneWidth()
  serverSays(serverInfo(false))
  renderAt('/dashboard', plainClient())
  await act(async () => {})
  expect(screen.queryByRole('button', { name: /^Downloads/ })).toBeNull()
  expect(asked().filter((url) => ACQUISITION_ROUTE.test(url))).toEqual([])
})

/* The Library settings button: on the Library page's title row; the rail's Library item unfolds its tabs. */

test('choosing a tab in the side rail keeps the page tab strip, so its capsule slides to the tab', async () => {
  for (const [path, item, target] of [
    ['/download/history', 'Download', 'Blocklist'],
    ['/library/settings/defaults', 'Library', 'Naming'],
    ['/releases/profiles', 'Releases', 'Sizes'],
    ['/download/indexers', 'Download', 'Download Clients'],
    ['/download/blocklist', 'Download', 'Indexers'],
  ] as const) {
    renderAt(path)
    const strip = await screen.findByRole('tablist', { name: /./ })
    const sub = screen.getByRole('link', { name: item }).closest('li')!.querySelector('.side-rail-sub') as HTMLElement
    fireEvent.click(within(sub).getByRole('link', { name: target }))
    await waitFor(() => expect(screen.getByRole('tab', { name: target })).toHaveAttribute('aria-selected', 'true'))
    expect(screen.getByRole('tablist', { name: /./ })).toBe(strip)
    cleanup()
  }
})

test('at phone width a section with one page and settings has a gear for its settings and no page chips', async () => {
  phoneWidth()
  renderAt('/requests')
  const gear = screen.getByRole('button', { name: 'Requests settings' })
  expect(gear).toHaveClass('section-gear')
  expect(screen.queryByRole('tablist')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Requests settings' }))
  await waitFor(() => expect(screen.getByRole('button', { name: 'Requests settings' })).toHaveAttribute('aria-pressed', 'true'))
})

test('at phone width Download has a chip for every page and no gear', () => {
  phoneWidth()
  renderAt('/download')
  expect(document.querySelector('.section-gear')).toBeNull()
  const chips = screen.getByRole('tablist', { name: 'Queue pages' })
  expect(within(chips).getAllByRole('tab').map((t) => t.textContent)).toEqual(['Queue', 'History', 'Blocklist', 'Indexers', 'Download Clients'])
})

test('at phone width the admin top bar has the Downloads pill (no WatchTogether): count and percent, the queue in a sheet, and See all', async () => {
  phoneWidth()
  const entry = (id: string, status: string) => ({ id, client_id: 'c', client_name: 'SAB', client_item_id: id, protocol: 'usenet', indexer_id: null, release_title: `Release ${id}`, guid: id, info_hash: null, size: 1, quality: '1080p', quality_name: '1080p', custom_formats: [], languages: [], target: null, state: 'downloading', message: null, created_at: '2026-11-01T00:00:00Z', updated_at: '2026-11-01T00:00:00Z', live: { status, total_bytes: 100, remaining_bytes: 40, eta_seconds: 120 } })
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) => String(url).includes('/download-queue')
    ? new Response(JSON.stringify({ items: [entry('a', 'downloading'), entry('b', 'downloading'), entry('c', 'paused')] }), { status: 200 })
    : new Response(JSON.stringify({ items: [], dropped: 0 }), { status: 200 })))
  renderAt('/users')
  const bar = document.querySelector<HTMLElement>('header.ph-bar')!
  expect(within(bar).queryByRole('button', { name: /^Watch Together/ })).toBeNull()
  const button = within(bar).getByRole('button', { name: 'Downloads' })
  expect(button.closest('.dl-pill')).toHaveAttribute('data-state', 'idle')
  // Two downloading, each 60 of 100 bytes in: the pill widens to "2 · 60%" round a ring at 60%.
  await waitFor(() => expect(button.querySelector('.dl-txt')).toHaveTextContent('2 · 60%'))
  expect(button.closest('.dl-pill')).toHaveAttribute('data-state', 'active')
  expect(button.closest<HTMLElement>('.dl-pill')!.style.getPropertyValue('--dl-p')).toBe('0.6')
  expect(button).toHaveAttribute('title', 'Downloads, 2 downloading, 60%')
  fireEvent.click(button)
  const sheet = await screen.findByRole('dialog', { name: 'Downloads' })
  expect(within(sheet).getAllByRole('listitem')).toHaveLength(3)
  expect(within(sheet).getByText('Release a')).toBeInTheDocument()
  fireEvent.click(within(sheet).getByRole('button', { name: 'See all' }))
  await waitFor(() => expect(screen.getByRole('heading', { name: 'Download' })).toBeInTheDocument())
})
