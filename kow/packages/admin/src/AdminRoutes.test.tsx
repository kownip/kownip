import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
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
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ items: [], dropped: 0 }), { status: 200 })))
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

test('"/" focuses the search unless typing in a field; Escape blurs', () => {
  renderAt('/library')
  const search = within(screen.getByRole('search')).getByRole('searchbox')
  act(() => {
    fireEvent.keyDown(document.body, { key: '/' })
  })
  expect(search).toHaveFocus()
  fireEvent.keyDown(search, { key: 'Escape' })
  expect(search).not.toHaveFocus()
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

test('the More screen lists every destination and More is current there', () => {
  renderAt('/more')
  expect(screen.getByRole('heading', { name: 'More' })).toBeInTheDocument()
  const all = within(screen.getByRole('navigation', { name: 'All pages' }))
  for (const name of ['Dashboard', 'Library', 'Requests', 'Releases', 'Download', 'Jobs', 'Users', 'Developer']) {
    expect(all.getByRole('link', { name })).toBeInTheDocument()
  }
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'More' })).toHaveAttribute('aria-current', 'page')
})

test('a page reached through More keeps More current in the tab bar, a tab page does not', () => {
  renderAt('/users')
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'More' })).toHaveAttribute('aria-current', 'page')
  cleanup()
  renderAt('/requests')
  expect(within(screen.getByRole('navigation', { name: 'Main' })).getByRole('link', { name: 'More' })).not.toHaveAttribute('aria-current')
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
  ['/releases', 'Releases', ['Settings', 'Profiles', 'Formats', 'Sizes']],
  ['/download', 'Download', ['History', 'Blocklist', 'Settings', 'Indexers', 'Download clients']],
])('the %s item unfolds its tabs and Settings while you are on it', async (path, name, tabs) => {
  renderAt(path)
  const subOf = () => screen.getByRole('link', { name }).closest('li')!.querySelector('.side-rail-sub') as HTMLElement
  await waitFor(() => expect(subOf()).not.toHaveAttribute('data-folded'))
  expect(within(subOf()).getAllByRole('link').map((l) => l.textContent)).toEqual(tabs)
  // Library's tabs stay folded away.
  const library = screen.getByRole('link', { name: 'Library' }).closest('li')!.querySelector('.side-rail-sub') as HTMLElement
  expect(library).toHaveAttribute('data-folded')
})

test('Settings in the Download list is folded on the page and unfolds on the settings view', async () => {
  renderAt('/download/history')
  const subOf = () => screen.getByRole('link', { name: 'Download' }).closest('li')!.querySelector('.side-rail-sub') as HTMLElement
  await waitFor(() => expect(subOf()).not.toHaveAttribute('data-folded'))
  expect(within(subOf()).getByRole('link', { name: 'History' })).toHaveAttribute('aria-current', 'page')
  expect(within(subOf()).queryByRole('link', { name: 'Queue' })).toBeNull()
  // The destination opens the queue from here.
  expect(screen.getByRole('link', { name: 'Download' }).getAttribute('href')).toMatch(/\/admin\/download$/)
  const settings = within(subOf()).getByRole('link', { name: 'Settings' })
  expect(settings).toHaveAttribute('aria-expanded', 'false')
  expect(settings.getAttribute('href')).toMatch(/\/admin\/download\/settings\/indexers$/)
  cleanup()
  renderAt('/download/settings/clients')
  await waitFor(() => expect(subOf()).not.toHaveAttribute('data-folded'))
  const open = within(subOf()).getByRole('link', { name: 'Settings' })
  expect(open).toHaveAttribute('aria-expanded', 'true')
  // In the settings view, Settings goes back to the page, as the settings button in the title row does.
  expect(open.getAttribute('href')).toMatch(/\/admin\/download$/)
  expect(within(subOf()).getByRole('link', { name: 'Download clients' })).toHaveAttribute('aria-current', 'page')
  expect(within(subOf()).getByRole('link', { name: 'History' })).not.toHaveAttribute('aria-current')
})

test('Download in the side rail opens the queue from History or Blocklist', async () => {
  renderAt('/download/blocklist')
  expect(await screen.findByText('Releases that failed. kownip does not grab them again.')).toBeTruthy()
  fireEvent.click(screen.getByRole('link', { name: 'Download' }))
  expect(await screen.findByText(/^What the download clients are fetching now/)).toBeTruthy()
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
    ['/releases/settings/profiles', 'Releases', 'Sizes'],
    ['/download/settings/indexers', 'Download', 'Download clients'],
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
