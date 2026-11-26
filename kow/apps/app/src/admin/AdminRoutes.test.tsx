import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes, useNavigate as useRouterNavigate } from 'react-router'
import { AdminPages } from './AdminRoutes'
import { adminPath } from './router'

/** The pages as the app mounts them, at admin/*; `path` is the page's own path ('/library'). */
function renderAt(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath(path)]}>
        <Routes>
          <Route path="admin/*" element={<AdminPages />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

beforeEach(() => {
  localStorage.clear()
  // the shell tests do not care about data: moss answers empty lists
  // The job queue (Jobs page) has its own shape; every other list answers empty.
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) => new Response(JSON.stringify(String(url).includes('/api/v1/admin/queue') ? { lanes: [], pending: {}, running: 0 } : { items: [], dropped: 0 }), { status: 200 })))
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

test('Actions menu: ArrowDown opens and focuses, arrows move, Escape returns focus', () => {
  renderAt('/library')
  const trigger = screen.getByRole('button', { name: 'Actions' })
  trigger.focus()
  fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  const items = screen.getAllByRole('menuitem') as [HTMLElement, HTMLElement, HTMLElement]
  expect(items.map((i) => i.textContent)).toEqual([
    'Scan all libraries',
    'Refresh metadata',
    'Clear cache',
  ])
  expect(items[0]).toHaveFocus()
  fireEvent.keyDown(items[0], { key: 'ArrowDown' })
  expect(items[1]).toHaveFocus()
  fireEvent.keyDown(items[1], { key: 'End' })
  expect(items[2]).toHaveFocus()
  fireEvent.keyDown(items[2], { key: 'Escape' })
  expect(screen.queryByRole('menu')).toBeNull()
  expect(trigger).toHaveFocus()
  expect(trigger).toHaveAttribute('aria-expanded', 'false')
})

test('choosing a mock action closes the menu and shows a toast', () => {
  renderAt('/library')
  fireEvent.click(screen.getByRole('button', { name: 'Actions' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Clear cache' }))
  expect(screen.queryByRole('menu')).toBeNull()
  expect(screen.getByRole('status')).toHaveTextContent(
    'Clear cache: mock action in this prototype, nothing was sent to kownip.',
  )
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

test('the More screen lists every page without a tab from the nav data, then Preferences and Sign out; More is current', () => {
  phoneWidth()
  renderAt('/more')
  expect(screen.getByRole('heading', { name: 'More' })).toBeInTheDocument()
  const main = screen.getByRole('main')
  for (const name of ['Library', 'Requests', 'Releases', 'Download', 'Users', 'Apps', 'Playback', 'Settings', 'Jobs', 'Issues', 'Logs', 'Developer', 'Preferences']) {
    expect(within(main).getByRole('button', { name })).toBeInTheDocument()
  }
  expect(within(main).queryByRole('button', { name: 'Dashboard' })).toBeNull()
  expect(within(main).queryByRole('button', { name: /Back to kownip/ })).toBeNull()
  const groups = within(main).getAllByRole('region').map((r) => r.getAttribute('aria-label'))
  expect(groups.at(-1)).toBe('Account')
  expect(within(main).getByRole('button', { name: 'Sign out' })).toHaveAttribute('data-tone', 'danger')
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'More' })).toHaveAttribute('aria-current', 'page')
})

test('the phone tab bar is exactly Dashboard and More', () => {
  phoneWidth()
  renderAt('/dashboard')
  const nav = screen.getByRole('navigation', { name: 'Main' })
  const tabs = [...nav.querySelectorAll<HTMLAnchorElement>('.side-rail-list > li:not(.secondary):not(.exit):not(.gap) > a')].map((a) => a.getAttribute('aria-label'))
  expect(tabs).toEqual(['Dashboard', 'More'])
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

test('at phone width the header is the shared phone top bar: the mark goes to the app', () => {
  phoneWidth()
  renderAt('/dashboard')
  const bar = document.querySelector<HTMLElement>('header.ph-bar')!
  expect(bar).not.toBeNull()
  expect(within(bar).getByRole('link', { name: 'kownip home' })).toHaveAttribute('href', '/')
})

const visibleTabs = () => [...screen.getByRole('navigation', { name: 'Main' }).querySelectorAll<HTMLAnchorElement>('.side-rail-list > li:not(.secondary):not(.exit):not(.gap) > a')]
  .map((a) => [a.getAttribute('aria-label'), a.getAttribute('aria-current') === 'page'])

test('a page opened from More becomes the middle tab, stays on Dashboard, and is replaced by the next one; a sub-page keeps it', async () => {
  phoneWidth()
  renderAt('/more')
  expect(visibleTabs()).toEqual([['Dashboard', false], ['More', true]])
  fireEvent.click(screen.getByRole('button', { name: 'Jobs' }))
  expect(visibleTabs()).toEqual([['Dashboard', false], ['Jobs', true], ['More', false]])
  expect(within(document.querySelector<HTMLElement>('header.ph-bar')!).getByRole('link', { name: 'kownip home' })).toBeInTheDocument()
  fireEvent.click(within(screen.getByRole('navigation', { name: 'Main' })).getByRole('link', { name: 'Dashboard' }))
  await waitFor(() => expect(visibleTabs()).toEqual([['Dashboard', true], ['Jobs', false], ['More', false]]))
  fireEvent.click(within(screen.getByRole('navigation', { name: 'Main' })).getByRole('link', { name: 'More' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Users' }))
  await waitFor(() => expect(visibleTabs()).toEqual([['Dashboard', false], ['Users', true], ['More', false]]))
  cleanup()
  renderAt('/jobs/7') // a sub-page: the tab is current, and Back goes up to Jobs
  expect(visibleTabs()).toEqual([['Dashboard', false], ['Jobs', true], ['More', false]])
  expect(within(document.querySelector<HTMLElement>('header.ph-bar')!).getByRole('button', { name: 'Back to Jobs' })).toBeInTheDocument()
})

test('coming back to the portal starts with Dashboard and More again', () => {
  phoneWidth()
  renderAt('/users')
  expect(visibleTabs()).toHaveLength(3)
  cleanup()
  renderAt('/dashboard')
  expect(visibleTabs()).toEqual([['Dashboard', true], ['More', false]])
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
  ['/requests', 'Requests', ['All', 'Settings']],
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

test('at phone width a section with pages has chips for its pages and a gear for its settings; picking a page goes there', async () => {
  phoneWidth()
  renderAt('/requests')
  const gear = screen.getByRole('button', { name: 'Requests settings' })
  expect(gear).toHaveClass('section-gear')
  const chips = screen.getByRole('tablist', { name: 'Waiting pages' })
  expect(within(chips).getAllByRole('tab').map((t) => t.textContent)).toEqual(['Waiting', 'All'])
  expect(within(chips).getByRole('tab', { name: 'Waiting' })).toHaveAttribute('aria-selected', 'true')
  fireEvent.click(within(chips).getByRole('tab', { name: 'All' }))
  await waitFor(() => expect(screen.getByRole('tab', { name: 'All' })).toHaveAttribute('aria-selected', 'true'))
  fireEvent.click(screen.getByRole('button', { name: 'Requests settings' }))
  await waitFor(() => expect(screen.getByRole('button', { name: 'Requests settings' })).toHaveAttribute('aria-pressed', 'true'))
})

test('at phone width the page chips and the gear replace the history entry: Back leaves the section', async () => {
  phoneWidth()
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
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
  fireEvent.click(within(screen.getByRole('tablist', { name: 'Waiting pages' })).getByRole('tab', { name: 'All' }))
  await waitFor(() => expect(screen.getByRole('tab', { name: 'All' })).toHaveAttribute('aria-selected', 'true'))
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

test('at phone width the admin top bar has Downloads (no Lounge): a count, the queue in a sheet, and See all', async () => {
  phoneWidth()
  const entry = (id: string, status: string) => ({ id, client_id: 'c', client_name: 'SAB', client_item_id: id, protocol: 'usenet', indexer_id: null, release_title: `Release ${id}`, guid: id, info_hash: null, size: 1, quality: '1080p', target: null, state: 'downloading', message: null, created_at: '2026-11-01T00:00:00Z', updated_at: '2026-11-01T00:00:00Z', live: { status, total_bytes: 100, remaining_bytes: 40, eta_seconds: 120 } })
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) => String(url).includes('/download-queue')
    ? new Response(JSON.stringify({ items: [entry('a', 'downloading'), entry('b', 'downloading'), entry('c', 'paused')] }), { status: 200 })
    : new Response(JSON.stringify({ items: [], dropped: 0 }), { status: 200 })))
  renderAt('/users')
  const bar = document.querySelector<HTMLElement>('header.ph-bar')!
  expect(within(bar).queryByRole('button', { name: /^Lounge/ })).toBeNull()
  const button = within(bar).getByRole('button', { name: 'Downloads' })
  await waitFor(() => expect(button.querySelector('.dl-badge')).toHaveTextContent('2'))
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
  const row = gear.closest('.title-row')!
  const controls = [...row.querySelectorAll('button, a, [role="switch"]')]
  expect(controls.at(-1)).toBe(gear)
})
