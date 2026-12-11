import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes, useNavigate as useRouterNavigate } from 'react-router'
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

test('the side rail starts expanded; the toggle collapses it, expands it again, and persists the choice', () => {
  renderAt('/library')
  const app = document.querySelector('.app') as HTMLElement
  const toggle = screen.getByRole('button', { name: 'Collapse sidebar' })
  expect(app).toHaveAttribute('data-side-rail', 'open')
  expect(toggle).toHaveAttribute('aria-expanded', 'true')
  expect(within(toggle).getByText('Collapse')).toHaveClass('hint')
  expect(toggle.querySelector('.tip')).toBeNull()
  expect(toggle.querySelector('.lbl')).toBeNull()
  fireEvent.click(toggle)
  expect(localStorage.getItem('kow.rail')).toBe('closed')
  expect(app).toHaveAttribute('data-side-rail', 'closed')
  expect(toggle).toHaveAttribute('aria-expanded', 'false')
  expect(within(toggle).getByText('Expand sidebar')).toHaveClass('tip')
  fireEvent.click(toggle)
  expect(localStorage.getItem('kow.rail')).toBe('open')
  expect(app).toHaveAttribute('data-side-rail', 'open')
})

test('sidebar starts collapsed when the saved choice is closed', () => {
  localStorage.setItem('kow.rail', 'closed')
  renderAt('/library')
  expect(screen.getByRole('button', { name: 'Collapse sidebar' })).toHaveAttribute('aria-expanded', 'false')
})

test('hovering the side rail does not widen it', () => {
  localStorage.setItem('kow.rail', 'closed')
  renderAt('/library')
  const app = document.querySelector('.app') as HTMLElement
  fireEvent.pointerEnter(screen.getByRole('navigation', { name: 'Main' }), { pointerType: 'mouse' })
  expect(app).toHaveAttribute('data-side-rail', 'closed')
})

test('Actions menu: ArrowDown opens and focuses, Escape returns focus', () => {
  renderAt('/library')
  const trigger = screen.getByRole('button', { name: 'Actions' })
  trigger.focus()
  fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  const items = screen.getAllByRole('menuitem')
  expect(items.map((i) => i.textContent)).toEqual(['Scan all libraries'])
  expect(items[0]).toHaveFocus()
  fireEvent.keyDown(items[0]!, { key: 'Escape' })
  expect(screen.queryByRole('menu')).toBeNull()
  expect(trigger).toHaveFocus()
  expect(trigger).toHaveAttribute('aria-expanded', 'false')
})

test('an outside click closes the account menu', () => {
  renderAt('/library')
  fireEvent.click(screen.getByRole('button', { name: 'Account menu' }))
  expect(screen.getByRole('menu', { name: 'Account' })).toBeInTheDocument()
  fireEvent.click(document.body)
  expect(screen.queryByRole('menu')).toBeNull()
})

test('redirects / to the dashboard and marks the current link', () => {
  renderAt('/')
  expect(screen.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeInTheDocument()
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'Dashboard' })).toHaveAttribute('aria-current', 'page')
  expect(within(nav).getByRole('link', { name: 'Library' })).not.toHaveAttribute('aria-current')
})

test('the developer route renders its page, not a placeholder', () => {
  renderAt('/developer')
  expect(screen.getByRole('heading', { name: 'Developer' })).toBeInTheDocument()
  expect(screen.queryByText('Not built yet.')).not.toBeInTheDocument()
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'Developer' })).toHaveAttribute('aria-current', 'page')
})

test('the libraries route serves the live page by default', () => {
  renderAt('/library')
  expect(screen.queryByText(/Counts, sizes, queued state and settings are mock data/)).toBeNull()
})

const phoneWidth = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))

/** The app's tab strip, which the portal wears at phone width: [label, current]. */
const appTabs = () => [...document.querySelectorAll<HTMLAnchorElement>('.ph-rail .side-rail-list a')].map((a) => [a.textContent, a.getAttribute('aria-current') === 'page'])

test('at phone width the portal has the app\'s tab strip (Home, Library, Lounge) with no tab current', () => {
  phoneWidth()
  renderAt('/dashboard')
  expect(appTabs()).toEqual([['Home', false], ['Library', false], ['Lounge', false]])
})

test('at phone width the portal\'s own More screen gives way to the app\'s More → System list', async () => {
  phoneWidth()
  renderAt('/more')
  expect(await screen.findByText('System list')).toBeInTheDocument()
})

/** 800px: the older 860px phone rules apply, the 760px phone layout does not. */
const width800 = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: /max-width:\s*(8[0-9]{2}|9[0-9]{2}|\d{4,})px/.test(query), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))

test('at 800px the tab bar is as on main: Dashboard, Library, Requests, Download and More, with no middle tab', () => {
  width800()
  const tabs = () => [...screen.getByRole('navigation', { name: 'Main' }).querySelectorAll<HTMLAnchorElement>('.side-rail-list > li:not(.secondary):not(.exit):not(.gap) > a')].map((a) => a.getAttribute('aria-label'))
  renderAt('/dashboard')
  expect(tabs()).toEqual(['Dashboard', 'Library', 'Requests', 'Download', 'More'])
  expect(document.querySelector('header.ph-bar')).toBeNull()
  cleanup()
  renderAt('/jobs') // a page from More: More is current, and it does not become a tab
  expect(tabs()).toEqual(['Dashboard', 'Library', 'Requests', 'Download', 'More'])
  expect(within(screen.getByRole('navigation', { name: 'Main' })).getByRole('link', { name: 'More' })).toHaveAttribute('aria-current', 'page')
})

/* ---- a server that does not find and download new media ---- */

const plainClient = () => new QueryClient({ defaultOptions: { queries: { retry: false } } })
const ACQUISITION_ROUTE = /\/(requests|indexers|download|release|grabs|blocklist|quality-profiles|custom-formats|tags)/
const asked = () => vi.mocked(fetch).mock.calls.map(([url]) => String(url))
/** moss answers GET /server with `info`. */
const serverSays = (info: Response | Promise<Response>) => vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) =>
  String(url).endsWith('/api/v1/server') ? info : new Response(JSON.stringify(emptyAnswer(String(url))), { status: 200 })))
const serverInfo = (acquisition: boolean) => new Response(JSON.stringify({ name: '', acquisition }), { status: 200 })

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

const backButton = () => within(document.querySelector<HTMLElement>('header.ph-bar')!).getByRole('button', { name: /^Back to/ })

test('at phone width Back on a System page slides to the System list; deeper in it goes up to the page', async () => {
  phoneWidth()
  renderAt('/users')
  expect(backButton()).toHaveAccessibleName('Back to System')
  fireEvent.click(backButton())
  expect(await screen.findByText('System list')).toBeInTheDocument()
  cleanup()
  renderAt('/download/history') // one of Download's own views: still the list
  expect(backButton()).toHaveAccessibleName('Back to System')
  cleanup()
  renderAt('/jobs/7') // a job: up to Jobs
  expect(backButton()).toHaveAccessibleName('Back to Jobs')
})

test('the side rail starts with a way back to where you came from', () => {
  renderAt('/library')
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'Back to Home' })).toHaveAttribute('href', '#/')
})

/* The Library settings button: on the Library page's title row; the rail's Library item unfolds its tabs. */
const settingItems = [
  { key: 'MOSS_LIBRARY_SCAN_INTERVAL', type: 'string', value: 'manual', source: 'default', writable: true, restart_required: false, description: 'x' },
  { key: 'MOSS_METADATA_LANGUAGE', type: 'string', value: 'en-US', source: 'default', writable: false, restart_required: false, description: 'x' },
]
function stubSettings() {
  localStorage.setItem('kow.settings.advanced', '1') // the keys above carry no `advanced: false`
  vi.stubGlobal('fetch', vi.fn(async (url: string) =>
    new Response(JSON.stringify(String(url).includes('/admin/config') ? { items: settingItems } : { items: [], dropped: 0 }), { status: 200 })))
}
const settingsButton = () => screen.getByRole('button', { name: 'Settings' })
const sub = () => document.querySelector('.side-rail-sub') as HTMLElement

test('the rail has no gear, and the Library item unfolds its tabs while you are on Library', async () => {
  renderAt('/library')
  expect(document.querySelector('.side-rail-trailing')).toBeNull()
  expect(settingsButton()).toHaveAttribute('aria-pressed', 'false')
  await waitFor(() => expect(sub()).not.toHaveAttribute('data-folded'))
  expect(within(sub()).getAllByRole('link').map((l) => l.textContent)).toEqual(['Settings', 'General', 'Metadata', 'Naming'])
  cleanup()
  renderAt('/dashboard')
  expect(screen.queryByRole('button', { name: 'Settings' })).toBeNull()
})

test.each([
  ['/requests', 'Requests', ['Settings']],
  ['/releases', 'Releases', ['Profiles', 'Formats', 'Sizes']],
  ['/download', 'Download', ['History', 'Blocklist', 'Indexers', 'Download Clients']],
])('the %s item unfolds its pages (and Settings, when it has settings) while you are on it', async (path, name, tabs) => {
  renderAt(path)
  const subOf = () => screen.getByRole('link', { name }).closest('li')!.querySelector('.side-rail-sub') as HTMLElement
  await waitFor(() => expect(subOf()).not.toHaveAttribute('data-folded'))
  expect(within(subOf()).getAllByRole('link').map((l) => l.textContent)).toEqual(tabs)
  // Library's tabs stay folded away.
  const library = screen.getByRole('link', { name: 'Library' }).closest('li')!.querySelector('.side-rail-sub') as HTMLElement
  expect(library).toHaveAttribute('data-folded')
})

test('Indexers and Download Clients are pages of Download, and an old settings link opens them', async () => {
  renderAt('/download/settings/clients')
  const subOf = () => screen.getByRole('link', { name: 'Download' }).closest('li')!.querySelector('.side-rail-sub') as HTMLElement
  await waitFor(() => expect(subOf()).not.toHaveAttribute('data-folded'))
  await waitFor(() => expect(within(subOf()).getByRole('link', { name: 'Download Clients' })).toHaveAttribute('aria-current', 'page'))
  expect(within(subOf()).getByRole('link', { name: 'Download Clients' }).getAttribute('href')).toMatch(/\/admin\/download\/clients$/)
  expect(within(subOf()).queryByRole('link', { name: 'Settings' })).toBeNull()
  // The side rail lists the pages; the title row has no buttons for them.
  expect(screen.queryByRole('button', { name: 'Indexers and clients' })).toBeNull()
  cleanup()
  renderAt('/releases/settings/formats')
  const releases = () => screen.getByRole('link', { name: 'Releases' }).closest('li')!.querySelector('.side-rail-sub') as HTMLElement
  await waitFor(() => expect(within(releases()).getByRole('link', { name: 'Formats' })).toHaveAttribute('aria-current', 'page'))
  expect(screen.queryByRole('button', { name: 'Rules' })).toBeNull()
})

test('Download in the side rail opens the queue from History or Blocklist', async () => {
  renderAt('/download/blocklist')
  expect(await screen.findByText('Releases that failed. kownip does not grab them again.')).toBeTruthy()
  fireEvent.click(screen.getByRole('link', { name: 'Download' }))
  expect(await screen.findByText(/^What the download clients are fetching now. kownip/)).toBeTruthy() // the full text (a phone shows the summary)
})

test('the settings button opens the Library settings view and closes it again', async () => {
  stubSettings()
  renderAt('/library')
  fireEvent.click(settingsButton())
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toEqual(['General', 'Metadata', 'Naming'])
  expect(settingsButton()).toHaveAttribute('aria-pressed', 'true')
  await waitFor(() => expect(sub()).not.toHaveAttribute('data-folded'))
  fireEvent.click(settingsButton())
  await waitFor(() => expect(screen.queryAllByRole('tab')).toHaveLength(0))
  expect(settingsButton()).toHaveAttribute('aria-pressed', 'false')
})

test('pressing Library in the side rail from the settings view goes back to the table', async () => {
  stubSettings()
  renderAt('/library/settings/metadata')
  await screen.findAllByRole('tab')
  const link = within(screen.getByRole('navigation', { name: 'Main' })).getByRole('link', { name: 'Library' })
  fireEvent.click(link)
  await waitFor(() => expect(screen.queryAllByRole('tab')).toHaveLength(0))
  expect(settingsButton()).toHaveAttribute('aria-pressed', 'false')
})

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

test('at phone width the gear replaces the history entry: Back leaves the section', async () => {
  phoneWidth()
  const client = acquisitionClient({ defaultOptions: { queries: { retry: false } } })
  let back = () => {}
  function BackHandle() { const navigate = useRouterNavigate(); back = () => { void navigate(-1) }; return null }
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={['/more/system', adminPath('/requests')]} initialIndex={1}>
        <BackHandle />
        <Routes>
          <Route path="more/system" element={<p>System list</p>} />
          <Route path="admin/*" element={<AdminPages />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  )
  fireEvent.click(screen.getByRole('button', { name: 'Requests settings' }))
  await waitFor(() => expect(screen.getByRole('button', { name: 'Requests settings' })).toHaveAttribute('aria-pressed', 'true'))
  act(() => back())
  expect(await screen.findByText('System list')).toBeInTheDocument()
})

test('at phone width Download has a chip for every page and no gear', () => {
  phoneWidth()
  renderAt('/download')
  expect(document.querySelector('.section-gear')).toBeNull()
  const chips = screen.getByRole('tablist', { name: 'Queue pages' })
  expect(within(chips).getAllByRole('tab').map((t) => t.textContent)).toEqual(['Queue', 'History', 'Blocklist', 'Indexers', 'Download Clients'])
})

test('at phone width a page without pages has no selector and no gear', () => {
  phoneWidth()
  renderAt('/users')
  expect(document.querySelector('.section-nav, .section-gear')).toBeNull()
})

test('at phone width the admin top bar has the Downloads pill (no Lounge): count and percent, the queue in a sheet, and See all', async () => {
  phoneWidth()
  const entry = (id: string, status: string) => ({ id, client_id: 'c', client_name: 'SAB', client_item_id: id, protocol: 'usenet', indexer_id: null, release_title: `Release ${id}`, guid: id, info_hash: null, size: 1, quality: '1080p', quality_name: '1080p', custom_formats: [], languages: [], target: null, state: 'downloading', message: null, created_at: '2026-11-01T00:00:00Z', updated_at: '2026-11-01T00:00:00Z', live: { status, total_bytes: 100, remaining_bytes: 40, eta_seconds: 120 } })
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) => String(url).includes('/download-queue')
    ? new Response(JSON.stringify({ items: [entry('a', 'downloading'), entry('b', 'downloading'), entry('c', 'paused')] }), { status: 200 })
    : new Response(JSON.stringify({ items: [], dropped: 0 }), { status: 200 })))
  renderAt('/users')
  const bar = document.querySelector<HTMLElement>('header.ph-bar')!
  expect(within(bar).queryByRole('button', { name: /^Lounge/ })).toBeNull()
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

test('the phone settings button uses the wide screen Settings icon and is the last control of the title row', () => {
  renderAt('/requests')
  const wide = screen.getByRole('button', { name: 'Settings' }).querySelector('svg')!.innerHTML
  cleanup()
  phoneWidth()
  renderAt('/requests')
  const gear = screen.getByRole('button', { name: 'Requests settings' })
  expect(gear.querySelector('svg')!.innerHTML).toBe(wide)
  const row = gear.closest('.kow-page-title')!
  const controls = [...row.querySelectorAll('button, a, [role="switch"]')]
  expect(controls.at(-1)).toBe(gear)
})
