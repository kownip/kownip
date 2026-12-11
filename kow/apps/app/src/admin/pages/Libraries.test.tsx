import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'

beforeEach(() => {
  localStorage.clear()
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const notFound = () => json({ error: { code: 'not_found', message: 'x' } }, 404)

const lib = (id: string, name: string, extra: object = {}) => ({
  id, name, kind: 'movies', storage_type: 'local', root_path: `/media/${id}`,
  scan_interval_s: 21600, created_at: '2026-01-01T00:00:00Z', can_delete_files: true,
  auto_metadata: true, ...extra,
})
const hoursAgo = (h: number) => new Date(Date.now() - h * 36e5).toISOString()

const scanJob = (key: string, result: object, extra: object = {}) => ({
  id: `job-${key}`, kind: 'scan', key, state: 'succeeded',
  tasks: { total: 5, done: 5, failed: 0 },
  started_at: hoursAgo(2), finished_at: hoursAgo(1.9), result, ...extra,
})
const okResult = { found: 5, added: 5, updated: 0, unchanged: 0, restored: 0, removed: 0, purged: 0, failed: [], failed_total: 0 }

const countOf = (libraryId: string, values: { movies?: number; series?: number; seasons?: number; episodes?: number; size_bytes?: number; files?: number; unprobed?: number; unmatched?: number } = {}) => ({
  library_id: libraryId, movies: 0, series: 0, episodes: 0, files: 0, unprobed: 0, unmatched: 0, ...values,
})

const dashboard = (counts: unknown[] = []) => ({
  generated_at: hoursAgo(0.1),
  unavailable: [],
  health: { status: 'ok' },
  server: { version: 'dev', spec_version: '0.6.0', uptime_s: 100, started_at: hoursAgo(1) },
  jobs: { running: 0, queued: 0, paused: 0, recent: [] },
  activity: { dropped: 0, recent: [] },
  library_counts: counts,
})

/**
 * GET routes are keyed by path and get the full URL (with the query); other methods by "METHOD path".
 * Handlers build a fresh Response on every call, because a Response body can be read only once.
 */
function stub(
  routes: Record<string, (url: string) => Response>,
  handlers: Record<string, () => Response> = {},
) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url).split('?')[0] ?? ''
      const method = init?.method ?? 'GET'
      if (method === 'POST' && path === '/api/v1/admin/schedules/check') {
        const text = String(JSON.parse(String(init?.body)).schedule)
        return json({ schedule: text, kind: 'interval', time_zone: 'UTC', next_runs: [] })
      }
      const handler = handlers[`${method} ${path}`]
      if (handler) return handler()
      return (method === 'GET' ? routes[path]?.(String(url)) : undefined) ?? notFound()
    }),
  )
}

/** Where the router is now, so a test can see a page of the app being opened. */
function Where() { return <output data-testid="where">{useLocation().pathname}</output> }

function renderLibraries(path = '/library') {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath(path)]}>
        <PagesMount />
        <Where />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const failedScan = scanJob('b', {
  ...okResult, added: 2, failed: [{ path: 'Dune (2021).mkv', message: 'failed to identify the file format' }], failed_total: 1,
})

const libraryList = () => screen.getByRole('list', { name: 'Libraries' })
/** A library's toggle: the button that unfolds its details (or selects it in select mode). */
const rowOf = (name: string) => within(libraryList()).getByRole('button', { name })
/** A library's header row: the toggle, the type icon, the name, the count and the state. */
const cardOf = (name: string) => rowOf(name).closest<HTMLElement>('.library-card-header')!
const selectedIds = () =>
  within(libraryList()).getAllByRole('listitem')
    .filter((card) => card.hasAttribute('data-selected'))
    .map((card) => card.querySelector('.nm')?.textContent)
const bulkButton = (name: string | RegExp) =>
  within(screen.getByRole('toolbar', { name: 'Library actions' })).getByRole('button', { name })
/** Enter select mode through the toolbar, without selecting anything. */
const enterSelectMode = () => fireEvent.click(bulkButton('Select mode'))

function standard() {
  stub({
    '/api/v1/libraries': () => json({ items: [
      lib('a', 'Films', { last_scan_at: hoursAgo(1.9) }),
      lib('b', 'Series', { kind: 'shows', last_scan_at: hoursAgo(1.9) }),
      lib('c', 'Home videos'),
    ] }),
    '/api/v1/jobs': () => json({ items: [
      scanJob('a', okResult), failedScan,
    ] }),
    '/api/v1/libraries/a/scan': () => json(scanJob('a', okResult)),
    '/api/v1/libraries/b/scan': () => json(failedScan),
    '/api/v1/libraries/c/scan': notFound,
    '/api/v1/admin/dashboard': () => json(dashboard([
      countOf('a', { movies: 1284, files: 1400, size_bytes: 4831838208, unprobed: 12, unmatched: 3 }),
      countOf('b', { series: 142, seasons: 11, size_bytes: 1649267441664, episodes: 9870, files: 9900, unprobed: 5, unmatched: 7 }),
      countOf('c'),
    ])),
  })
}

test("a library's name links to its page, except in select mode, where a click selects the row", async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')
  expect(within(cardOf('Films')).getByRole('link', { name: 'Films' })).toHaveAttribute('href', expect.stringMatching(/\/library\/a$/))
  enterSelectMode()
  expect(within(cardOf('Films')).queryByRole('link', { name: 'Films' })).toBeNull()
})

test('library cards show the kind icon, path, count, and scan state in name order', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  const names = within(libraryList()).getAllByRole('listitem').map((item) => item.querySelector('.nm')?.textContent)
  expect(names).toEqual(['Films', 'Home videos', 'Series'])
  const films = cardOf('Films')
  expect(films.querySelector('.library-card-glyph svg')).toBeInTheDocument()
  expect(within(films).queryByText('/media/a')).toBeNull()
  expect(within(films).getByText('1,284 movies')).toBeInTheDocument()
  expect(within(films).getByText('Scanned')).toBeInTheDocument()
  expect(within(cardOf('Series')).getByText('142 shows')).toBeInTheDocument()
  expect(within(cardOf('Home videos')).getByText('Not scanned yet')).toBeInTheDocument()
  expect(screen.queryByRole('table', { name: 'Libraries' })).toBeNull()
})

test('a scanned library with clean counts is Healthy, and one with open items stays Scanned', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [
      lib('a', 'Films', { last_scan_at: hoursAgo(1.9) }),
      lib('b', 'Series', { kind: 'shows', last_scan_at: hoursAgo(1.9) }),
    ] }),
    '/api/v1/jobs': () => json({ items: [scanJob('a', okResult), scanJob('b', okResult)] }),
    '/api/v1/admin/dashboard': () => json(dashboard([
      countOf('a', { movies: 4, files: 4 }),
      countOf('b', { series: 1, episodes: 3, files: 3, unmatched: 1 }),
    ])),
  })
  renderLibraries()
  await screen.findByText('Films')

  await waitFor(() => expect(within(cardOf('Films')).getByText('Healthy')).toBeInTheDocument())
  expect(within(cardOf('Series')).getByText('Scanned')).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Filter libraries' }))
  expect(screen.getByRole('menuitemradio', { name: /^Healthy \(1\)/ })).toBeInTheDocument()
  expect(screen.getByRole('menuitemradio', { name: /^Scanned \(1\)/ })).toBeInTheDocument()
})

test('the filter icon narrows by kind or state and shows the active filter', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  const openFilter = () => fireEvent.click(screen.getByRole('button', { name: /^Filter/ }))
  const choose = (name: RegExp) => {
    openFilter()
    fireEvent.click(screen.getByRole('menuitemradio', { name }))
  }

  openFilter()
  const all = screen.getByRole('menuitemradio', { name: /^All libraries \(3\)/ })
  expect(all).toBeInTheDocument()
  // The checked entry is the standard on-state: a highlighted row, never a tick.
  expect(all).toHaveClass('selected')
  expect(all).toHaveAttribute('aria-checked', 'true')
  expect(all).not.toHaveAttribute('aria-current')
  expect(all.querySelector('.check')).toBeNull()
  expect(screen.getByRole('menuitemradio', { name: /^Movies \(2\)/ })).toBeInTheDocument()
  expect(screen.getByRole('menuitemradio', { name: /^Shows \(1\)/ })).toBeInTheDocument()
  expect(screen.getByRole('menuitemradio', { name: /^Running \(0\)/ })).toBeInTheDocument()
  expect(screen.getByRole('menuitemradio', { name: /^Failed files \(1\)/ })).toBeInTheDocument()
  expect(screen.getByRole('menuitemradio', { name: /^Not scanned \(1\)/ })).toBeInTheDocument()
  expect(screen.getByRole('menuitemradio', { name: /^Scanned \(1\)/ })).toBeInTheDocument()

  fireEvent.click(screen.getByRole('menuitemradio', { name: /^Movies \(2\)/ }))
  const moviesTrigger = screen.getByRole('button', { name: 'Filter: Movies' })
  expect(moviesTrigger).toHaveClass('on')
  expect(moviesTrigger).not.toHaveAttribute('title')
  expect(moviesTrigger.querySelector('.tip')).toHaveTextContent('Filter: Movies')
  expect(screen.queryByText('Series')).toBeNull()
  expect(screen.getByText('2 of 3 libraries')).toBeInTheDocument()

  openFilter()
  expect(screen.getByRole('menuitemradio', { name: /^Movies \(2\)/ })).toHaveClass('selected')
  expect(screen.getByRole('menuitemradio', { name: /^All libraries \(3\)/ })).not.toHaveClass('selected')
  openFilter()

  choose(/^Failed files \(1\)/)
  expect(screen.getByRole('button', { name: 'Filter: Failed files' })).toBeInTheDocument()
  const list = libraryList()
  expect(within(list).getByText('Series')).toBeInTheDocument()
  expect(within(list).queryByText('Films')).toBeNull()
  expect(screen.getByText('1 of 3 libraries')).toBeInTheDocument()

  choose(/^All libraries/)
  expect(screen.getByRole('button', { name: 'Filter libraries' })).toBeInTheDocument()
  expect(screen.getByText('3 libraries')).toBeInTheDocument()
  expect(screen.getByText('Films')).toBeInTheDocument()
})

test('a filter with no matching library shows one empty message', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  fireEvent.click(screen.getByRole('button', { name: 'Filter libraries' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: /^Running \(0\)/ }))
  expect(screen.getByText('No library matches this view.')).toBeInTheDocument()
  expect(screen.queryByRole('list', { name: 'Libraries' })).toBeNull()
  expect(screen.queryByText(/No movies libraries/)).toBeNull()
})

test('expanded details show facts, library counts, and status notes', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Series')
  fireEvent.click(rowOf('Series'))

  const details = await screen.findByRole('group', { name: 'Series details' })
  expect(rowOf('Series').closest('li')).toHaveAttribute('data-material', 'panel')
  expect(details.closest('li')).toBe(rowOf('Series').closest('li'))
  expect(details.closest('li')).not.toBe(rowOf('Films').closest('li'))
  for (const text of [
    'In this library', 'Library details', 'Folder', '/media/b', 'Added', 'Storage', 'local', 'Last scan', '142', '9,870', '9,900', '11', '1.5 TB',
    'The last scan failed to process 1 file.', '7 items have no metadata match.', '5 files need probing.',
  ]) {
    expect(within(details).getByText(text)).toBeInTheDocument()
  }
})

test('changes in expanded details save and the row actions target that library', async () => {
  const films = lib('a', 'Films')
  stub({
    '/api/v1/libraries': () => json({ items: [films] }),
    '/api/v1/jobs': () => json({ items: [] }),
    '/api/v1/admin/dashboard': () => json(dashboard()),
  }, {
    'PATCH /api/v1/libraries/a': () => json(films),
    'POST /api/v1/libraries/a/scan': () => json({ id: 'scan', promoted: false }),
    'POST /api/v1/libraries/a/metadata/refresh': () => json({ id: 'metadata', promoted: false }),
  })
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.click(rowOf('Films'))

  const details = within(await screen.findByRole('group', { name: 'Films details' }))
  fireEvent.click(details.getByRole('button', { name: 'Scan schedule: Every 6 hours' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Every hour' }))
  const metadata = details.getByRole('switch', { name: 'Automatically look up metadata' })
  await waitFor(() => expect(screen.getByText('Library saved.')).toBeInTheDocument())
  await waitFor(() => expect(metadata).toBeEnabled())
  fireEvent.click(metadata)
  await waitFor(() => expect(vi.mocked(fetch).mock.calls.filter(([, init]) => init?.method === 'PATCH')).toHaveLength(2))
  expect(vi.mocked(fetch).mock.calls.filter(([, init]) => init?.method === 'PATCH').map(([url, init]) => [
    url, JSON.parse(String(init?.body)),
  ])).toEqual([
    ['/api/v1/libraries/a', { scan_schedule: '1h' }],
    ['/api/v1/libraries/a', { auto_metadata: false }],
  ])

  fireEvent.click(details.getByRole('button', { name: 'Scan library' }))
  fireEvent.click(details.getByRole('button', { name: 'Refresh metadata' }))
  await waitFor(() => expect(vi.mocked(fetch).mock.calls.filter(([, init]) => init?.method === 'POST').map(([url]) => url)).toEqual([
    '/api/v1/libraries/a/scan', '/api/v1/libraries/a/metadata/refresh',
  ]))

  fireEvent.click(details.getByRole('button', { name: 'Edit library' }))
  const drawer = await screen.findByRole('dialog', { name: 'Edit Films' })
  fireEvent.keyDown(drawer, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  fireEvent.click(details.getByRole('button', { name: 'Open library' }))
  expect(screen.getByTestId('where')).toHaveTextContent('/library/a')
})

test('the edit modal holds only the editable form, with no details, counts, jobs or remove section', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(within(screen.getByRole('menu', { name: 'Actions for Films' })).getByRole('menuitem', { name: 'Edit library' }))

  const dialog = await screen.findByRole('dialog', { name: 'Edit Films' })
  expect(within(dialog).getByLabelText('Name')).toHaveValue('Films')
  expect(within(dialog).getByRole('button', { name: 'Scan schedule: Every 6 hours' })).toBeInTheDocument()
  // Kind and root path are read-only facts, not fields.
  const location = within(dialog).getByLabelText('Fixed at creation')
  expect(within(location).getByText('Kind').nextElementSibling).toHaveTextContent('Movies')
  expect(within(location).getByText('Root path').nextElementSibling).toHaveTextContent('/media/a')
  expect(within(dialog).queryByRole('textbox', { name: /Kind|Root path/ })).toBeNull()
  expect(within(dialog).getByText(/kownip fixes the kind and root path at creation/)).toBeInTheDocument()
  expect(within(dialog).getByRole('button', { name: 'Save' })).toBeInTheDocument()

  expect(within(dialog).queryByRole('heading', { name: 'Details' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Counts' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Failed files' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Jobs' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Remove' })).toBeNull()
  expect(within(dialog).queryByText('Last scan')).toBeNull()
  expect(within(dialog).queryByRole('button', { name: 'Remove library' })).toBeNull()
  // A centred modal with two groups: what can change, then where the library is.
  expect(dialog.querySelector('.drawer-modal')).not.toBeNull()
  expect(within(dialog).getAllByRole('group').map((g) => g.querySelector('legend')?.textContent)).toEqual(['General', 'Options', 'Location'])
  expect(within(dialog).getByRole('button', { name: 'Cancel' })).toBeInTheDocument()
})

test('pointer and keyboard clicks toggle one expanded library at a time', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  fireEvent.click(rowOf('Home videos'))
  expect(rowOf('Home videos')).toHaveAttribute('aria-expanded', 'true')
  expect(rowOf('Home videos')).not.toHaveAttribute('aria-pressed', 'true')
  await screen.findByRole('group', { name: 'Home videos details' })

  const row = rowOf('Films')
  row.focus()
  fireEvent.click(row, { detail: 0 })
  expect(rowOf('Home videos')).toHaveAttribute('aria-expanded', 'false')
  expect(screen.queryByRole('group', { name: 'Home videos details' })).toBeNull()
  expect(row).toHaveAttribute('aria-expanded', 'true')
  await screen.findByRole('group', { name: 'Films details' })

  fireEvent.click(row, { detail: 0 })
  expect(row).toHaveAttribute('aria-expanded', 'false')
  expect(screen.queryByRole('group', { name: 'Films details' })).toBeNull()
  expect(row).toHaveFocus()
})

test('in select mode a click toggles a row and Space toggles the focused row', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  expect(rowOf('Films')).not.toHaveAttribute('aria-pressed', 'true')
  fireEvent.click(rowOf('Films'))
  expect(rowOf('Films')).toHaveAttribute('aria-pressed', 'true')
  expect(screen.getByText('1 selected')).toBeInTheDocument()

  fireEvent.click(rowOf('Films'))
  expect(rowOf('Films')).not.toHaveAttribute('aria-pressed', 'true')
  expect(screen.getByText('0 selected')).toBeInTheDocument()
  // Deselecting the last row does not leave the mode.
  expect(bulkButton('Select all 3 libraries')).toBeInTheDocument()

  const row = rowOf('Films')
  row.focus()
  fireEvent.click(row, { detail: 0 })
  expect(rowOf('Films')).toHaveAttribute('aria-pressed', 'true')
  fireEvent.keyDown(row, { key: 'Enter' })
  expect(row).toHaveAttribute('aria-expanded', 'true')
  expect(row).toHaveAttribute('aria-pressed', 'true')
})

test('shift-click selects the visible range from the last plain click', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(rowOf('Films'))
  // Shift-clicking the anchor row itself keeps it selected rather than toggling it off.
  fireEvent.click(rowOf('Films'), { shiftKey: true })
  expect(selectedIds()).toEqual(['Films'])

  // A shift-click from the anchor adds every row up to the target.
  fireEvent.click(rowOf('Series'), { shiftKey: true })
  expect(selectedIds()).toEqual(['Films', 'Home videos', 'Series'])

  // The anchor stays put on a shift-click; a plain click elsewhere starts a new range.
  fireEvent.click(rowOf('Home videos'))
  expect(selectedIds()).toEqual(['Films', 'Series'])
  fireEvent.click(rowOf('Films'), { shiftKey: true })
  expect(selectedIds()).toEqual(['Films', 'Home videos', 'Series'])
})

test('a shift-click with no anchor starts the range for the next shift-click', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  // No plain click first: the shift-click toggles and becomes the anchor, so a second one extends.
  fireEvent.click(rowOf('Films'), { shiftKey: true })
  expect(selectedIds()).toEqual(['Films'])
  fireEvent.click(rowOf('Series'), { shiftKey: true })
  expect(selectedIds()).toEqual(['Films', 'Home videos', 'Series'])
})

test('select mode is one button: it enters empty, then selects or clears the visible rows', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  const button = () => within(screen.getByRole('toolbar', { name: 'Library actions' }))
    .getByRole('button', { name: /^(Select mode|Select all|Deselect all)/ })
  const shape = () => ({
    paths: button().querySelectorAll('svg path').length,
    rects: button().querySelectorAll('svg rect').length,
  })

  // Off: the select-mode icon (one box), not pressed.
  expect(button()).toHaveAccessibleName('Select mode')
  expect(button()).toHaveAttribute('aria-pressed', 'false')
  expect(shape()).toEqual({ paths: 1, rects: 1 })
  expect(within(button()).getByText('Select mode')).toHaveClass('tip')
  expect(screen.queryByRole('button', { name: /^Scan/ })).toBeNull()

  // Entering selects nothing; the button becomes select all and stays unpressed.
  fireEvent.click(button())
  expect(selectedIds()).toEqual([])
  expect(button()).toHaveAccessibleName('Select all 3 libraries')
  expect(button()).toHaveAttribute('aria-pressed', 'false')
  // The select-all icon is two boxes: the back box's top and right edges plus the front box.
  expect(shape()).toEqual({ paths: 2, rects: 1 })
  expect(screen.getByText('0 selected')).toBeInTheDocument()
  expect(bulkButton('Scan 0 selected libraries')).toBeDisabled()
  expect(bulkButton('Leave select mode')).toBeInTheDocument()

  // Pressing it selects every visible row and stays in the mode.
  fireEvent.click(button())
  expect(selectedIds()).toEqual(['Films', 'Home videos', 'Series'])
  expect(button()).toHaveAccessibleName('Deselect all 3 libraries')
  expect(button()).toHaveAttribute('aria-pressed', 'true')

  // Pressing it again clears that selection but keeps the mode.
  fireEvent.click(button())
  expect(selectedIds()).toEqual([])
  expect(button()).toHaveAccessibleName('Select all 3 libraries')
  expect(button()).toHaveAttribute('aria-pressed', 'false')
  expect(bulkButton('Leave select mode')).toBeInTheDocument()

  // Visible rows only: two Movies libraries, then the widened view leaves Series alone.
  fireEvent.click(screen.getByRole('button', { name: 'Filter libraries' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: /^Movies \(2\)/ }))
  expect(button()).toHaveAccessibleName('Select all 2 libraries')
  fireEvent.click(button())
  expect(selectedIds()).toEqual(['Films', 'Home videos'])
  expect(button()).toHaveAccessibleName('Deselect all 2 libraries')

  fireEvent.click(screen.getByRole('button', { name: 'Filter: Movies' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: /^All libraries/ }))
  expect(selectedIds()).toEqual(['Films', 'Home videos'])
  expect(button()).toHaveAccessibleName('Select all 3 libraries')
  expect(button()).toHaveAttribute('aria-pressed', 'false')
})

test('the clear control leaves select mode and clears the selection, and Escape leaves it too', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(rowOf('Films'))
  expect(selectedIds()).toEqual(['Films'])
  fireEvent.click(bulkButton('Clear selection'))
  expect(selectedIds()).toEqual([])
  expect(screen.queryByText('1 selected')).toBeNull()
  expect(screen.queryByRole('button', { name: /^Scan/ })).toBeNull()
  expect(bulkButton('Select mode')).toHaveAttribute('aria-pressed', 'false')

  // With nothing selected the same control says leave, and still exits.
  enterSelectMode()
  expect(bulkButton('Leave select mode')).toBeInTheDocument()
  fireEvent.click(bulkButton('Leave select mode'))
  expect(bulkButton('Select mode')).toBeInTheDocument()

  // Escape leaves the mode, but a menu gets the key first and the mode stays.
  enterSelectMode()
  fireEvent.click(screen.getByRole('button', { name: 'Filter libraries' }))
  expect(screen.getByRole('menu', { name: 'Filter libraries' })).toBeInTheDocument()
  fireEvent.keyDown(screen.getByRole('menu', { name: 'Filter libraries' }), { key: 'Escape' })
  expect(screen.queryByRole('menu')).toBeNull()
  expect(bulkButton('Select all 3 libraries')).toBeInTheDocument()

  fireEvent.keyDown(document.body, { key: 'Escape' })
  expect(bulkButton('Select mode')).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: /^Scan/ })).toBeNull()
})

test('a filter prunes the selection', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(bulkButton('Select all 3 libraries'))
  expect(selectedIds()).toEqual(['Films', 'Home videos', 'Series'])

  fireEvent.click(screen.getByRole('button', { name: 'Filter libraries' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: /^Failed files \(1\)/ }))
  expect(selectedIds()).toEqual(['Series'])
  expect(screen.getByText('1 selected')).toBeInTheDocument()

})

test('the toolbar leads with the count, then the action groups, each divided once', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  const toolbar = screen.getByRole('toolbar', { name: 'Library actions' })
  const count = within(toolbar).getByText('3 libraries')
  const selectMode = bulkButton('Select mode')
  const add = within(toolbar).getByRole('button', { name: 'Add library' })
  const filter = within(toolbar).getByRole('button', { name: 'Filter libraries' })
  expect(within(toolbar).queryByRole('button', { name: 'Table settings' })).toBeNull()
  const actions = within(toolbar).getByRole('button', { name: 'Actions' })

  const follows = (first: Element, second: Element) =>
    Boolean(first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING)
  expect(follows(count, selectMode)).toBe(true)
  expect(follows(selectMode, add)).toBe(true)
  expect(follows(add, filter)).toBe(true)
  expect(follows(filter, actions)).toBe(true)

  // Only between groups that both have something in them: no orphan divider with no selection.
  const dividers = () => toolbar.querySelectorAll('.tool-divider')
  expect(dividers()).toHaveLength(2)
  expect(dividers()[0]).toHaveAttribute('aria-hidden', 'true')

  // The mode's actions sit left of the same button, which now selects all.
  fireEvent.click(selectMode)
  expect(follows(bulkButton('Scan 0 selected libraries'), selectMode)).toBe(true)
  expect(follows(bulkButton('Leave select mode'), selectMode)).toBe(true)
  expect(follows(selectMode, add)).toBe(true)
  expect(dividers()).toHaveLength(3)

  fireEvent.click(bulkButton('Select all 3 libraries'))
  expect(follows(bulkButton('Scan 3 selected libraries'), selectMode)).toBe(true)
  expect(follows(bulkButton('Clear selection'), selectMode)).toBe(true)
  expect(follows(add, filter)).toBe(true)
})

test('the toolbar shows bulk actions only in select mode, disabled with nothing selected', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  const toolbar = screen.getByRole('toolbar', { name: 'Library actions' })
  expect(within(toolbar).getByRole('button', { name: 'Select mode' })).toBeInTheDocument()
  expect(within(toolbar).queryByRole('button', { name: /^Scan/ })).toBeNull()
  expect(within(toolbar).queryByRole('button', { name: /^Remove/ })).toBeNull()

  fireEvent.click(within(toolbar).getByRole('button', { name: 'Select mode' }))
  // The actions appear with the mode, even with nothing selected, and wait for a selection.
  expect(within(toolbar).getByRole('button', { name: 'Scan 0 selected libraries' })).toBeDisabled()
  expect(within(toolbar).getByRole('button', { name: 'Refresh metadata for 0 selected libraries' })).toBeDisabled()
  expect(within(toolbar).getByRole('button', { name: 'Remove 0 selected libraries' })).toBeDisabled()
  expect(within(toolbar).getByText('0 selected')).toBeInTheDocument()

  fireEvent.click(rowOf('Films'))
  expect(within(toolbar).getByRole('button', { name: 'Scan 1 selected library' })).toBeEnabled()
  expect(within(toolbar).getByRole('button', { name: 'Refresh metadata for 1 selected library' })).toBeEnabled()
  expect(within(toolbar).getByRole('button', { name: 'Remove 1 selected library' })).toBeEnabled()
  expect(within(toolbar).getByText('1 selected')).toBeInTheDocument()

  fireEvent.click(within(toolbar).getByRole('button', { name: 'Clear selection' }))
  expect(screen.queryByText('1 selected')).toBeNull()
  expect(within(toolbar).queryByRole('button', { name: /^Scan/ })).toBeNull()
  expect(within(toolbar).getByRole('button', { name: 'Select mode' })).toBeInTheDocument()
})

test('the toolbar has one live region for the selection and announces clearing it', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  const toolbar = screen.getByRole('toolbar', { name: 'Library actions' })
  enterSelectMode()
  fireEvent.click(bulkButton('Select all 3 libraries'))

  const live = toolbar.querySelectorAll('[aria-live]')
  expect(live).toHaveLength(1)
  expect(live[0]).toHaveTextContent('3 libraries selected')
  // The visible count is a label, not a second announcement of the same change.
  expect(within(toolbar).getByText('3 selected')).not.toHaveAttribute('aria-live')

  fireEvent.click(within(toolbar).getByRole('button', { name: 'Clear selection' }))
  expect(toolbar.querySelectorAll('[aria-live]')).toHaveLength(1)
  expect(toolbar.querySelector('[aria-live]')).toHaveTextContent('Selection cleared')
  expect(within(toolbar).queryByText('3 selected')).toBeNull()
})

test('the toolbar icons carry a quiet tip that matches their accessible name, not a native title', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  const toolbar = screen.getByRole('toolbar', { name: 'Library actions' })
  const button = (name: string) => within(toolbar).getByRole('button', { name })
  const hasTip = (element: HTMLElement, text: string) => {
    expect(element).not.toHaveAttribute('title')
    const tips = element.querySelectorAll('.tip')
    expect(tips).toHaveLength(1)
    expect(tips[0]).toHaveAttribute('aria-hidden', 'true')
    expect(tips[0]).toHaveTextContent(text)
  }

  hasTip(button('Select mode'), 'Select mode')
  hasTip(button('Add library'), 'Add library')
  hasTip(button('Filter libraries'), 'Filter libraries')
  hasTip(button('Actions'), 'Actions')

  fireEvent.click(button('Select mode'))
  hasTip(button('Select all 3 libraries'), 'Select all 3 libraries')

  fireEvent.click(button('Select all 3 libraries'))
  hasTip(button('Deselect all 3 libraries'), 'Deselect all 3 libraries')
  hasTip(button('Scan 3 selected libraries'), 'Scan 3 selected libraries')
  hasTip(button('Refresh metadata for 3 selected libraries'), 'Refresh metadata for 3 selected libraries')
  hasTip(button('Remove 3 selected libraries'), 'Remove 3 selected libraries')
  hasTip(button('Clear selection'), 'Clear selection')

  fireEvent.click(button('Filter libraries'))
  fireEvent.click(screen.getByRole('menuitemradio', { name: /^Movies \(2\)/ }))
  hasTip(button('Filter: Movies'), 'Filter: Movies')
  hasTip(button('Scan 2 selected libraries'), 'Scan 2 selected libraries')
})

test('double-click opens the edit drawer without navigating or toggling the selection twice', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  const cell = rowOf('Films')
  fireEvent.click(cell, { detail: 1 })
  fireEvent.click(cell, { detail: 2 })
  fireEvent.doubleClick(rowOf('Films'))

  expect(await screen.findByRole('dialog', { name: 'Edit Films' })).toBeInTheDocument()
  expect(libraryList()).toBeInTheDocument()
  expect(screen.queryByRole('heading', { name: 'Films', level: 1 })).toBeNull()
  // The first click of the double-click selected the row once; the second did not undo it.
  expect(selectedIds()).toEqual(['Films'])
})

test('bulk scan posts one request per selected library and one summary toast', async () => {
  const posted: string[] = []
  stub(
    {
      '/api/v1/libraries': () => json({ items: [
        lib('a', 'Films', { last_scan_at: hoursAgo(3) }),
        lib('b', 'Series', { kind: 'shows', last_scan_at: hoursAgo(3) }),
        lib('c', 'Home videos'),
      ] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
      '/api/v1/libraries/b/scan': notFound,
      '/api/v1/libraries/c/scan': notFound,
    },
    {
      'POST /api/v1/libraries/a/scan': () => {
        posted.push('a')
        return json({ ...scanJob('a', okResult), state: 'running', finished_at: undefined }, 202)
      },
      'POST /api/v1/libraries/b/scan': () => {
        posted.push('b')
        return json({ ...scanJob('b', okResult), state: 'running', finished_at: undefined }, 202)
      },
      'POST /api/v1/libraries/c/scan': () => {
        posted.push('c')
        return json({ ...scanJob('c', okResult), state: 'running', finished_at: undefined }, 202)
      },
    },
  )
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(rowOf('Films'))
  fireEvent.click(rowOf('Series'), { shiftKey: true })
  fireEvent.click(bulkButton('Scan 3 selected libraries'))

  await waitFor(() => expect(posted.sort()).toEqual(['a', 'b', 'c']))
  expect(await screen.findByText('Scanning 3 libraries.')).toBeInTheDocument()
  expect(screen.queryByText(/^Scan started/)).toBeNull()
})

test('a second bulk Scan click while the batch is pending posts nothing more', async () => {
  const posted: string[] = []
  let release: (() => void) | undefined
  const gate = new Promise<void>((resolve) => { release = resolve })
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url).split('?')[0] ?? ''
      const method = init?.method ?? 'GET'
      if (method === 'POST' && path === '/api/v1/libraries/a/scan') {
        posted.push('a')
        await gate
        return json({ ...scanJob('a', okResult), state: 'running', finished_at: undefined }, 202)
      }
      if (path === '/api/v1/libraries') return json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(3) })] })
      if (path === '/api/v1/jobs') return json({ items: [] })
      return notFound()
    }),
  )
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(rowOf('Films'))
  const scan = bulkButton('Scan 1 selected library')
  fireEvent.click(scan)
  await waitFor(() => expect(posted).toEqual(['a']))

  // Both bulk buttons are disabled while the batch runs, and the handler itself refuses a second
  // submit that arrives before that disabled state paints.
  expect(scan).toBeDisabled()
  expect(bulkButton('Refresh metadata for 1 selected library')).toBeDisabled()
  fireEvent.click(scan)
  fireEvent.click(scan)
  expect(posted).toEqual(['a'])

  await act(async () => { release?.() })
  expect(await screen.findByText('Scanning 1 library.')).toBeInTheDocument()
  expect(posted).toEqual(['a'])
})

test('bulk metadata refresh posts once per selected library', async () => {
  const posted: string[] = []
  stub(
    {
      '/api/v1/libraries': () => json({ items: [
        lib('a', 'Films', { last_scan_at: hoursAgo(3) }),
        lib('b', 'Series', { kind: 'shows', last_scan_at: hoursAgo(3) }),
        lib('c', 'Home videos'),
      ] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
      '/api/v1/libraries/b/scan': notFound,
      '/api/v1/libraries/c/scan': notFound,
    },
    {
      'POST /api/v1/libraries/a/metadata/refresh': () => {
        posted.push('a')
        return json({ ...scanJob('a', okResult), kind: 'metadata', state: 'running', finished_at: undefined }, 202)
      },
      'POST /api/v1/libraries/b/metadata/refresh': () => {
        posted.push('b')
        return json({ ...scanJob('b', okResult), kind: 'metadata', state: 'running', finished_at: undefined }, 202)
      },
      'POST /api/v1/libraries/c/metadata/refresh': () => {
        posted.push('c')
        return json({ ...scanJob('c', okResult), kind: 'metadata', state: 'running', finished_at: undefined }, 202)
      },
    },
  )
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(rowOf('Films'))
  fireEvent.click(rowOf('Series'), { shiftKey: true })
  fireEvent.click(bulkButton('Refresh metadata for 3 selected libraries'))

  await waitFor(() => expect(posted.sort()).toEqual(['a', 'b', 'c']))
  expect(await screen.findByText('Metadata refresh started for 3 libraries.')).toBeInTheDocument()
})

test('the remove dialog lists the selected names and Cancel deletes nothing', async () => {
  let deleted = false
  standard()
  const base = vi.mocked(fetch)
  const realFetch = base.getMockImplementation()!
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    if (String(url).includes('/api/v1/libraries/') && init?.method === 'DELETE') {
      deleted = true
      return new Response(null, { status: 204 })
    }
    return realFetch(url, init)
  }))
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(rowOf('Films'))
  fireEvent.click(rowOf('Home videos'), { shiftKey: true })
  fireEvent.click(bulkButton('Remove 2 selected libraries'))

  const dialog = await screen.findByRole('alertdialog', { name: 'Remove 2 libraries?' })
  expect(within(dialog).getAllByRole('listitem').map((item) => item.textContent)).toEqual(['Films', 'Home videos'])
  expect(within(dialog).getByText(/files on disk are not touched/)).toBeInTheDocument()

  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }))
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(deleted).toBe(false)
  expect(screen.getByText('2 selected')).toBeInTheDocument()

  // Escape is the other way out, and focus returns to the control that opened the dialog.
  const remove = bulkButton('Remove 2 selected libraries')
  remove.focus()
  fireEvent.click(remove)
  const again = await screen.findByRole('alertdialog', { name: 'Remove 2 libraries?' })
  fireEvent.keyDown(again, { key: 'Escape' })
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(remove).toHaveFocus()
  expect(deleted).toBe(false)
})

test('a row menu on a multi-selection offers only the actions that apply to all of them', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(bulkButton('Select all 3 libraries'))
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  const menu = screen.getByRole('menu', { name: 'Actions for 3 selected libraries' })
  expect(within(menu).getAllByRole('menuitem').map((item) => item.textContent)).toEqual([
    'Scan selected',
    'Refresh metadata of selected',
    'Remove selected',
  ])
})

test('the row menu of a multi-selection acts on every selected library', async () => {
  const posted: string[] = []
  const accept = (what: string, id: string) => () => {
    posted.push(`${what} ${id}`)
    return json({ ...scanJob(id, okResult), state: 'running', finished_at: undefined }, 202)
  }
  stub(
    {
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films'), lib('b', 'Series', { kind: 'shows' })] }),
      '/api/v1/jobs': () => json({ items: [] }),
    },
    {
      'POST /api/v1/libraries/a/scan': accept('scan', 'a'),
      'POST /api/v1/libraries/b/scan': accept('scan', 'b'),
      'POST /api/v1/libraries/a/metadata/refresh': accept('refresh', 'a'),
      'POST /api/v1/libraries/b/metadata/refresh': accept('refresh', 'b'),
    },
  )
  renderLibraries()
  await screen.findByText('Films')
  enterSelectMode()
  fireEvent.click(bulkButton('Select all 2 libraries'))
  const pick = (action: string) => {
    fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
    fireEvent.click(screen.getByRole('menuitem', { name: action }))
  }

  pick('Scan selected')
  expect(await screen.findByText('Scanning 2 libraries.')).toBeInTheDocument()
  expect(posted.sort()).toEqual(['scan a', 'scan b'])
  pick('Refresh metadata of selected')
  expect(await screen.findByText('Metadata refresh started for 2 libraries.')).toBeInTheDocument()
  expect(posted.sort()).toEqual(['refresh a', 'refresh b', 'scan a', 'scan b'])
  pick('Remove selected')
  expect(screen.getByRole('alertdialog', { name: 'Remove 2 libraries?' })).toBeInTheDocument()
})

test('the row menu lists its actions in order with one divider before Edit library', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  const menu = screen.getByRole('menu', { name: 'Actions for Films' })
  const entries = Array.from(menu.children).map((entry) =>
    entry.getAttribute('role') === 'separator' ? 'separator' : entry.textContent,
  )
  expect(entries).toEqual([
    'Open library',
    'Scan library',
    'Refresh metadata',
    'Rename files',
    'separator',
    'Edit library',
    'Remove library',
  ])

  expect(rowOf('Films')).toHaveAttribute('aria-expanded', 'false')
})

test('Rename files in the row menu opens the rename preview of that library', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(within(screen.getByRole('menu', { name: 'Actions for Films' })).getByRole('menuitem', { name: 'Rename files' }))
  expect(await screen.findByRole('dialog', { name: 'Rename files in Films' })).toBeInTheDocument()
})

test('a running job adds Cancel job before the divider and leaves the rest of the menu in place', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(3) })] }),
    '/api/v1/jobs': () => json({ items: [{
      id: 'j', kind: 'scan', key: 'a', state: 'running', started_at: hoursAgo(0.1),
      tasks: { total: 10, done: 4, failed: 0 },
      progress: { phase: 'probing', found: 40, to_probe: 10, probed: 4 },
    }] }),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  await screen.findByText('Films')

  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  const menu = screen.getByRole('menu', { name: 'Actions for Films' })
  const entries = Array.from(menu.children).map((entry) =>
    entry.getAttribute('role') === 'separator' ? 'separator' : entry.textContent,
  )
  expect(entries).toEqual([
    'Open library',
    'Scan library',
    'Refresh metadata',
    'Rename files',
    'Cancel job',
    'separator',
    'Edit library',
    'Remove library',
  ])
})

test('Open library goes to the library page', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(within(screen.getByRole('menu', { name: 'Actions for Films' })).getByRole('menuitem', { name: 'Open library' }))
  await waitFor(() => expect(screen.getByTestId('where').textContent).toMatch(/^\/library\/\w+/))
})

test('confirming removes only the selected libraries and clears the selection', async () => {
  const deleted: string[] = []
  let gone = false
  stub(
    {
      '/api/v1/libraries': () => json({ items: gone
        ? [lib('b', 'Series', { kind: 'shows' }), lib('c', 'Home videos')]
        : [lib('a', 'Films'), lib('b', 'Series', { kind: 'shows' }), lib('c', 'Home videos')] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
      '/api/v1/libraries/b/scan': notFound,
      '/api/v1/libraries/c/scan': notFound,
    },
    {
      'DELETE /api/v1/libraries/a': () => {
        deleted.push('a')
        gone = true
        return new Response(null, { status: 204 })
      },
      'DELETE /api/v1/libraries/b': () => {
        deleted.push('b')
        return new Response(null, { status: 204 })
      },
    },
  )
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(rowOf('Films'))
  const remove = bulkButton('Remove 1 selected library')
  remove.focus()
  fireEvent.click(remove)
  const dialog = await screen.findByRole('alertdialog', { name: 'Remove 1 library?' })
  expect(within(dialog).getByRole('button', { name: 'Remove 1 library' })).toBeInTheDocument()
  fireEvent.click(within(dialog).getByRole('button', { name: 'Remove 1 library' }))

  await waitFor(() => expect(deleted).toEqual(['a']))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
  expect(await screen.findByText('Removed 1 library.')).toBeInTheDocument()
  expect(screen.queryByText('1 selected')).toBeNull()
  await waitFor(() => expect(screen.queryByText('Films')).toBeNull())
  // The Remove button that opened the dialog unmounts with the selection, so focus goes to the
  // select-mode control instead of falling back to the body.
  expect(bulkButton('Select mode')).toHaveFocus()
})

test('a busy library stays named in the dialog with its reason and only it stays selected', async () => {
  const deleted: string[] = []
  let firstAttempt = true
  stub(
    {
      '/api/v1/libraries': () => json({ items: deleted.includes('a')
        ? [lib('b', 'Series', { kind: 'shows' }), lib('c', 'Home videos')]
        : [lib('a', 'Films'), lib('b', 'Series', { kind: 'shows' }), lib('c', 'Home videos')] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
      '/api/v1/libraries/b/scan': notFound,
      '/api/v1/libraries/c/scan': notFound,
    },
    {
      'DELETE /api/v1/libraries/a': () => {
        deleted.push('a')
        return new Response(null, { status: 204 })
      },
      'DELETE /api/v1/libraries/b': () => {
        if (firstAttempt) {
          firstAttempt = false
          return json({ error: { code: 'library_busy', message: 'job running' } }, 409)
        }
        deleted.push('b')
        return new Response(null, { status: 204 })
      },
    },
  )
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(rowOf('Films'))
  fireEvent.click(rowOf('Series'))
  fireEvent.click(bulkButton('Remove 2 selected libraries'))
  fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Remove 2 libraries' }))

  const dialog = await screen.findByRole('alertdialog', { name: 'Remove 1 library?' })
  expect(within(dialog).getByRole('alert')).toHaveTextContent('A job is running for this library. Cancel it before removing the library.')
  expect(within(dialog).getAllByText('Series').length).toBeGreaterThan(0)
  expect(await screen.findByText(/Removed 1 library\. 1 library failed: A job is running/)).toBeInTheDocument()
  expect(rowOf('Series')).toHaveAttribute('aria-pressed', 'true')

  // Retrying from the open dialog removes the one that was left.
  fireEvent.click(within(dialog).getByRole('button', { name: 'Remove 1 library' }))
  await waitFor(() => expect(deleted).toEqual(['a', 'b']))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
  expect(await screen.findByText('Removed 1 library.')).toBeInTheDocument()
  expect(screen.queryByText('1 selected')).toBeNull()
})

test('a row Scan posts to moss and refreshes the list', async () => {
  let reads = 0
  let scanned = false
  stub(
    {
      '/api/v1/libraries': () => {
        reads += 1
        return json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(3) })] })
      },
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
    },
    {
      'POST /api/v1/libraries/a/scan': () => {
        scanned = true
        return json({ ...scanJob('a', okResult), state: 'running', finished_at: undefined }, 202)
      },
    },
  )
  renderLibraries()
  await screen.findByText('Films')
  const before = reads

  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Scan library' }))

  await waitFor(() => expect(scanned).toBe(true))
  expect(await screen.findByText('Scan started.')).toBeInTheDocument()
  await waitFor(() => expect(reads).toBeGreaterThan(before))
})

test('Scan all libraries posts one scan per library', async () => {
  const posted: string[] = []
  stub(
    {
      '/api/v1/libraries': () => json({ items: [
        lib('a', 'Films', { last_scan_at: hoursAgo(3) }),
        lib('b', 'Series', { kind: 'shows', last_scan_at: hoursAgo(3) }),
      ] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
      '/api/v1/libraries/b/scan': notFound,
    },
    {
      'POST /api/v1/libraries/a/scan': () => {
        posted.push('a')
        return json({ ...scanJob('a', okResult), state: 'running', finished_at: undefined }, 202)
      },
      'POST /api/v1/libraries/b/scan': () => {
        posted.push('b')
        return json({ ...scanJob('b', okResult), state: 'running', finished_at: undefined }, 202)
      },
    },
  )
  renderLibraries()
  await screen.findByText('Films')

  fireEvent.click(screen.getByRole('button', { name: 'Actions' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Scan all libraries' }))

  await waitFor(() => expect(posted.sort()).toEqual(['a', 'b']))
  expect(await screen.findByText('Scanning all libraries.')).toBeInTheDocument()
})

test('Remove library opens a centred page dialog with its name and deletes only on confirm', async () => {
  const deleted: string[] = []
  stub(
    {
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(3) })] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
    },
    {
      'DELETE /api/v1/libraries/a': () => {
        deleted.push('a')
        return new Response(null, { status: 204 })
      },
    },
  )
  renderLibraries()
  await screen.findByText('Films')

  const menuTrigger = screen.getByRole('button', { name: 'Actions for Films' })
  fireEvent.click(menuTrigger)
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove library' }))

  // The row menu opens the page dialog directly: no drawer behind it.
  expect(screen.queryByRole('dialog')).toBeNull()
  const confirm = await screen.findByRole('alertdialog', { name: 'Remove Films?' })
  expect(confirm.querySelector('.confirm-layer')).toHaveClass('page')
  expect(within(confirm).getAllByRole('listitem').map((item) => item.textContent)).toEqual(['Films'])
  expect(within(confirm).getByText(/files on disk are not touched/)).toBeInTheDocument()

  fireEvent.click(within(confirm).getByRole('button', { name: 'Cancel' }))
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(deleted).toEqual([])
  expect(menuTrigger).toHaveFocus()

  fireEvent.click(menuTrigger)
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove library' }))
  fireEvent.click(within(await screen.findByRole('alertdialog', { name: 'Remove Films?' }))
    .getByRole('button', { name: 'Remove library' }))

  await waitFor(() => expect(deleted).toEqual(['a']))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
  expect(await screen.findByText('Removed 1 library.')).toBeInTheDocument()
})

function stubDelete(libs: object[], urls: string[]) {
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? 'GET'
    if (method === 'DELETE') {
      urls.push(String(url))
      return json({ files_deleted: 3, files_failed: 0, directories_removed: 1 })
    }
    const path = String(url).split('?')[0]
    if (path === '/api/v1/libraries') return json({ items: libs })
    if (path === '/api/v1/jobs') return json({ items: [] })
    return notFound()
  }))
}

async function openRemove(name: string) {
  await screen.findByText(name)
  fireEvent.click(screen.getByRole('button', { name: `Actions for ${name}` }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove library' }))
  return screen.findByRole('alertdialog', { name: `Remove ${name}?` })
}

test('ticking delete files shows a red warning and sends the flag', async () => {
  const urls: string[] = []
  stubDelete([lib('a', 'Films', { last_scan_at: hoursAgo(3) })], urls)
  renderLibraries()
  const dialog = await openRemove('Films')

  const box = within(dialog).getByRole('checkbox', { name: 'Also delete the files from disk' })
  expect(box).toBeEnabled()
  expect(within(dialog).queryByRole('alert')).toBeNull()

  fireEvent.click(box)
  expect(within(dialog).getByRole('alert')).toHaveTextContent("This can't be undone.")
  const confirm = within(dialog).getByRole('button', { name: 'Delete library and files' })
  expect(confirm).toBeEnabled()
  fireEvent.click(confirm)

  await waitFor(() => expect(urls).toEqual(['/api/v1/libraries/a?delete_files=true']))
})

test('the delete-files option is off when moss cannot write to the folder', async () => {
  const urls: string[] = []
  stubDelete([lib('a', 'Films', { last_scan_at: hoursAgo(3), can_delete_files: false })], urls)
  renderLibraries()
  const dialog = await openRemove('Films')

  expect(within(dialog).getByRole('checkbox', { name: 'Also delete the files from disk' })).toBeDisabled()
  expect(within(dialog).getByText(/can't write to this folder/)).toBeInTheDocument()

  fireEvent.click(within(dialog).getByRole('button', { name: 'Remove library' }))
  await waitFor(() => expect(urls).toEqual(['/api/v1/libraries/a']))
})

test('a busy library keeps the page confirmation open and explains why it cannot be removed', async () => {
  stub(
    {
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(3) })] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
    },
    {
      'DELETE /api/v1/libraries/a': () =>
        json({ error: { code: 'library_busy', message: 'job running' } }, 409),
    },
  )
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove library' }))
  fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Remove library' }))

  const dialog = await screen.findByRole('alertdialog', { name: 'Remove Films?' })
  expect(within(dialog).getByRole('alert')).toHaveTextContent(
    'A job is running for this library. Cancel it before removing the library.',
  )
  expect(within(dialog).getAllByText('Films').length).toBeGreaterThan(0)
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('the edit form PATCHes the name and interval and leaves kind and root path read-only', async () => {
  let patched: unknown
  stub(
    {
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(3) })] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
    },
    {
      'PATCH /api/v1/libraries/a': () => {
        patched = true
        return json(lib('a', 'Films renamed'))
      },
    },
  )
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Edit library' }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit Films' })

  // Kind and root path are read-only facts, not fields.
  const location = within(dialog).getByLabelText('Fixed at creation')
  expect(within(location).getByText('Kind').nextElementSibling).toHaveTextContent('Movies')
  expect(within(location).getByText('Root path').nextElementSibling).toHaveTextContent('/media/a')
  expect(within(dialog).queryByRole('textbox', { name: /Kind|Root path/ })).toBeNull()
  fireEvent.change(within(dialog).getByLabelText('Name'), { target: { value: 'Films renamed' } })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Scan schedule: Every 6 hours' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Every day at midnight' }))
  fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }))

  await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([, init]) => init?.method === 'PATCH')).toBe(true))
  expect(patched).toBe(true)
  expect(await screen.findByText('Library saved.')).toBeInTheDocument()
  // A saved edit closes the modal.
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Edit Films' })).toBeNull())
  // The PATCH is one body with every editable field, leaving a library's auto_metadata untouched.
  const patch = vi.mocked(fetch).mock.calls.find(([, init]) => init?.method === 'PATCH')
  expect(JSON.parse(String(patch?.[1]?.body))).toEqual({
    name: 'Films renamed', scan_schedule: '@daily', auto_metadata: true,
  })
})

test('Cancel closes the edit modal without a save', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Edit library' }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit Films' })
  fireEvent.change(within(dialog).getByLabelText('Name'), { target: { value: 'Not saved' } })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(vi.mocked(fetch).mock.calls.some(([, init]) => init?.method === 'PATCH')).toBe(false)
})

test('an empty name shows its error under the Name field and sends nothing', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Edit library' }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit Films' })
  const name = within(dialog).getByLabelText('Name')
  fireEvent.change(name, { target: { value: '  ' } })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }))
  expect(await within(dialog).findByText('Give the library a name.')).toBeInTheDocument()
  expect(name).toHaveAttribute('aria-invalid', 'true')
  expect(vi.mocked(fetch).mock.calls.some(([, init]) => init?.method === 'PATCH')).toBe(false)
})

const metadataSwitch = (dialog: HTMLElement) => within(dialog).getByRole('switch', { name: 'Automatically look up metadata' })

test('the metadata switch starts from the library and saves new true and false values', async () => {
  const patchBody = (index: number) => {
    const call = vi.mocked(fetch).mock.calls.filter(([, init]) => init?.method === 'PATCH')[index]
    return JSON.parse(String(call?.[1]?.body)) as Record<string, unknown>
  }
  stub(
    {
      '/api/v1/libraries': () => json({ items: [
        lib('a', 'Films', { auto_metadata: true }),
        lib('b', 'Home videos', { auto_metadata: false }),
      ] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
      '/api/v1/libraries/b/scan': notFound,
    },
    {
      'PATCH /api/v1/libraries/a': () => json(lib('a', 'Films', { auto_metadata: false })),
      'PATCH /api/v1/libraries/b': () => json(lib('b', 'Home videos', { auto_metadata: true })),
    },
  )
  const first = renderLibraries()
  await screen.findByText('Films')

  // Films starts with metadata on; turning it off is the only change the save sends.
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Edit library' }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit Films' })
  expect(metadataSwitch(dialog)).toBeChecked()
  fireEvent.click(metadataSwitch(dialog))
  expect(metadataSwitch(dialog)).not.toBeChecked()
  fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }))
  await screen.findByText('Library saved.')
  expect(patchBody(0)).toEqual({ name: 'Films', scan_schedule: '6h', auto_metadata: false })

  first.unmount()
  renderLibraries()
  await screen.findByText('Home videos')
  // Home videos starts with metadata off; turning it on saves the true value back.
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Home videos' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Edit library' }))
  const again = await screen.findByRole('dialog', { name: 'Edit Home videos' })
  expect(metadataSwitch(again)).not.toBeChecked()
  fireEvent.click(metadataSwitch(again))
  expect(metadataSwitch(again)).toBeChecked()
  fireEvent.click(within(again).getByRole('button', { name: 'Save' }))
  await screen.findByText('Library saved.')
  expect(patchBody(1)).toEqual({ name: 'Home videos', scan_schedule: '6h', auto_metadata: true })
})

test('a running job marks its library as running and shows progress', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(3) })] }),
    '/api/v1/jobs': () => json({ items: [{
      id: 'j', kind: 'scan', key: 'a', state: 'running', started_at: hoursAgo(0.1),
      tasks: { total: 10, done: 4, failed: 0 },
      progress: { phase: 'probing', found: 40, to_probe: 10, probed: 4 },
    }] }),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  expect(await screen.findByText('Scanning')).toBeInTheDocument()
  expect(screen.getByText('4 of 10')).toBeInTheDocument()
})

test('moss unreachable on first load shows an error with a retry', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('network') }))
  renderLibraries()
  expect(await screen.findByText("Couldn't load the libraries")).toBeInTheDocument()
  // A failed fetch is a network error: the panel says the server cannot be reached.
  expect(screen.getByText(/Can't reach the server/)).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument()
})

test('no libraries invites adding one', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  expect(await screen.findByText(/No libraries yet/)).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Add your first library' })).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Refresh' })).toBeNull()
})

test('a link with ?add opens the wizard, and closing it leaves the page', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries('/library?add')
  const dialog = await screen.findByRole('dialog', { name: 'Add library' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Add library' })).not.toBeInTheDocument())
})

async function openAddForm() {
  fireEvent.click(await screen.findByRole('button', { name: 'Add library' }))
  return screen.getByRole('dialog', { name: 'Add library' })
}

const next = (dialog: HTMLElement) => fireEvent.click(within(dialog).getByRole('button', { name: 'Next' }))
function fsAt(path: string) {
  return () => json({ path, parent: '/', entries: [], truncated: false })
}
const candidate = (name: string, extra: object = {}) => ({
  name, root_path: `/mnt/media/${name}`, kind: 'movies', confidence: 'high', reason: `${name} looks right`,
  existing_library: null, recommended: true, ...extra,
})
/** What moss answers when it looks inside the chosen folder. */
function detection(shape: 'library' | 'collection' | 'empty', extra: object = {}) {
  return () => json({
    path: '/srv/media/documentaries', name: 'documentaries', shape, kind: shape === 'empty' ? null : 'shows', confidence: 'high',
    reason: '3 of 3 sampled folders hold Season folders', existing_library: null,
    items: shape === 'collection' ? [candidate('movies'), candidate('tv', { kind: 'shows' }), candidate('lost+found', { kind: null, confidence: undefined, recommended: false, note: 'no video files found' })] : [],
    truncated: false, ...extra,
  })
}
const PREVIEW = '/api/v1/libraries/import/preview'
/** The folder stage: wait for the listing, then Next, which looks inside the folder and moves on. */
async function chooseFolder(dialog: HTMLElement) {
  await within(dialog).findByRole('button', { name: 'Parent folder' })
  next(dialog)
  await within(dialog).findByRole('heading', { level: 3, name: /What do you want to call it\?|libraries/ })
}
/** Walk the single-library wizard: folder, name and type, access, options. Stops before submitting. */
async function walkAddForm(dialog: HTMLElement, values: { name?: string; kind?: 'Movies' | 'Series'; interval?: string } = {}) {
  await chooseFolder(dialog)
  if (values.name !== undefined) fireEvent.change(within(dialog).getByLabelText('Name'), { target: { value: values.name } })
  if (values.kind) fireEvent.click(within(dialog).getByRole('radio', { name: new RegExp(values.kind) }))
  next(dialog)
  next(dialog)
  if (values.interval !== undefined) {
    fireEvent.click(within(dialog).getByRole('button', { name: 'Scan schedule: Every 6 hours' }))
    fireEvent.click(screen.getByRole('menuitemradio', { name: values.interval }))
  }
}
const lastPost = () => {
  const call = vi.mocked(fetch).mock.calls.find(([, init]) => init?.method === 'POST')
  return call ? JSON.parse(String(call[1]?.body)) : undefined
}

test('adding a library posts it to moss, closes the form and confirms', async () => {
  const created = lib('d', 'Documentaries')
  let posted = false
  stub(
    {
      '/api/v1/admin/fs': fsAt('/srv/media/documentaries'),
      [PREVIEW]: detection('library', { kind: 'shows' }),
      '/api/v1/libraries': () => json({ items: [] }),
      '/api/v1/jobs': () => json({ items: [] }),
    },
    { 'POST /api/v1/libraries': () => { posted = true; return json(created, 201) } },
  )
  renderLibraries()
  expect(await screen.findByText(/No libraries yet/)).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Add your first library' }))
  const dialog = screen.getByRole('dialog', { name: 'Add library' })
  await walkAddForm(dialog, { name: '  Documentaries  ', interval: 'Every day at midnight' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Add library' }))
  await waitFor(() => expect(posted).toBe(true))
  expect(lastPost()).toEqual({
    name: 'Documentaries',
    kind: 'shows',
    root_path: '/srv/media/documentaries',
    scan_schedule: '@daily',
  })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(await screen.findByText('Added Documentaries.')).toBeInTheDocument()
})

test('a folder another library uses shows the moss error and keeps the form open', async () => {
  stub(
    {
      '/api/v1/admin/fs': fsAt('/media/a'),
      [PREVIEW]: detection('library', { path: '/media/a', name: 'a' }),
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
    },
    {
      'POST /api/v1/libraries': () =>
        json({ error: { code: 'library_exists', message: 'root_path already used', details: { library_id: 'a' } } }, 409),
    },
  )
  renderLibraries()
  const dialog = await openAddForm()
  await walkAddForm(dialog, { name: 'Films again' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Add library' }))
  expect(await within(dialog).findByRole('alert')).toHaveTextContent('Another library already uses that folder.')
  expect(screen.getByRole('dialog', { name: 'Add library' })).toBeInTheDocument()
})

test('the add wizard needs a real folder before it looks inside, and a name before it moves on', async () => {
  let posted = false
  stub(
    {
      // The typed folder holds a season, so the test can see the list open it.
      '/api/v1/admin/fs': (url) => new URL(url, location.href).searchParams.get('path') === '/media/shows'
        ? json({ path: '/media/shows', parent: '/media', entries: [{ name: 'Season 1', path: '/media/shows/Season 1' }], truncated: false })
        : fsAt('/media')(),
      [PREVIEW]: detection('library', { path: '/media/shows', name: 'shows' }),
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
    },
    { 'POST /api/v1/libraries': () => { posted = true; return json(lib('b', 'Shows'), 201) } },
  )
  renderLibraries()
  const dialog = await openAddForm()
  await within(dialog).findByRole('button', { name: 'Parent folder' })
  fireEvent.change(within(dialog).getByLabelText('Folder'), { target: { value: 'not/absolute' } })
  next(dialog)
  expect(await within(dialog).findByRole('alert')).toHaveTextContent('Type or open a folder')
  fireEvent.change(within(dialog).getByLabelText('Folder'), { target: { value: '/media/shows' } })
  // The list opens the typed folder after a short pause. moss has then confirmed the folder, so Next looks inside.
  expect(await within(dialog).findByRole('button', { name: 'Season 1' })).toBeInTheDocument()
  next(dialog)
  expect(await within(dialog).findByRole('heading', { name: 'What do you want to call it?' })).toBeInTheDocument()
  expect(within(dialog).getByLabelText('Name')).toHaveValue('shows')
  fireEvent.change(within(dialog).getByLabelText('Name'), { target: { value: '  ' } })
  next(dialog)
  expect(await within(dialog).findByRole('alert')).toHaveTextContent('Give the library a name.')
  expect(posted).toBe(false)
})

test('the name and type arrive filled in from what moss found in the folder', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/srv/media/documentaries'),
    [PREVIEW]: detection('library', { kind: 'shows', reason: '3 of 3 sampled folders hold Season folders' }),
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
    '/api/v1/jobs': () => json({ items: [] }),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  expect(within(dialog).getByLabelText('Name')).toHaveValue('documentaries')
  expect(within(dialog).getByRole('radio', { name: /Series/ })).toBeChecked()
  expect(within(dialog).getByText(/3 of 3 sampled folders hold Season folders/)).toBeInTheDocument()
})

test('a folder of mixed libraries offers each one and no way to make them a single library', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/mnt/media'),
    [PREVIEW]: detection('collection', { path: '/mnt/media', name: 'media' }),
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
    '/api/v1/jobs': () => json({ items: [] }),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  expect(within(dialog).getByRole('heading', { name: 'This folder holds 3 libraries' })).toBeInTheDocument()
  expect(within(dialog).getByRole('checkbox', { name: 'Add movies' })).toBeChecked()
  expect(within(dialog).getByRole('checkbox', { name: 'Add lost+found' })).not.toBeChecked()
  expect(within(within(dialog).getByRole('radiogroup', { name: 'Kind for tv' })).getByRole('radio', { name: 'Series' })).toBeChecked()
  expect(within(dialog).getByRole('button', { name: 'Next' })).toBeEnabled()
  expect(within(dialog).queryByRole('button', { name: 'Add as one library' })).not.toBeInTheDocument()
  expect(within(dialog).getByText(/both movies and series/)).toBeInTheDocument()
})

test('a folder of same-kind libraries can still be added as one library', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/mnt/media'),
    [PREVIEW]: detection('collection', {
      path: '/mnt/media', name: 'media',
      items: [candidate('films'), candidate('classics')],
    }),
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
    '/api/v1/jobs': () => json({ items: [] }),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Add as one library' }))
  expect(await within(dialog).findByRole('heading', { name: 'What do you want to call it?' })).toBeInTheDocument()
  expect(within(dialog).getByLabelText('Name')).toHaveValue('media')
})

test('the Next button is not reused as the submit button on the last stage', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/srv/media'),
    [PREVIEW]: detection('library'),
    '/api/v1/libraries': () => json({ items: [] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  next(dialog)
  // One DOM node that turns from type=button into type=submit mid-click submits that same click, so the form
  // would be sent (and closed) before the last stage is ever seen.
  const button = within(dialog).getByRole('button', { name: 'Next' })
  fireEvent.click(button)
  expect(within(dialog).getByRole('heading', { name: 'Last details' })).toBeInTheDocument()
  expect(button.isConnected).toBe(false)
  expect(lastPost()).toBeUndefined()
})

test('stepper checks only the steps before the current one', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/srv/media'),
    [PREVIEW]: detection('library'),
    '/api/v1/libraries': () => json({ items: [] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  next(dialog)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Back' }))
  await within(dialog).findByRole('heading', { name: 'What do you want to call it?' })
  expect(within(dialog).queryAllByText('✓')).toHaveLength(1)
})

test('importing a folder of libraries sends the chosen ones, renamed, and starts their scans', async () => {
  let body: { items: { name: string; kind: string; root_path: string }[]; scan_schedule: string } | undefined
  let scanned = false
  stub(
    {
      '/api/v1/admin/fs': fsAt('/mnt/media'),
      [PREVIEW]: detection('collection', { path: '/mnt/media', name: 'media' }),
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
    },
    {
      'POST /api/v1/libraries/import': () => {
        const call = vi.mocked(fetch).mock.calls.find(([u]) => String(u).endsWith('/libraries/import'))
        body = JSON.parse(String(call?.[1]?.body))
        return json({ results: body!.items.map((it, i) => ({ name: it.name, root_path: it.root_path, status: 'created', library: lib(`n${i}`, it.name) })) })
      },
      'POST /api/v1/libraries/n0/scan': () => { scanned = true; return json({ id: 'job', kind: 'scan', state: 'queued' }, 202) },
    },
  )
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  fireEvent.change(within(dialog).getByRole('textbox', { name: 'Name for tv' }), { target: { value: 'TV Shows' } })
  fireEvent.click(within(dialog).getByRole('checkbox', { name: 'Add movies' }))
  next(dialog)
  next(dialog)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Add 1 library' }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(await screen.findByText('Added 1 library. Scans started.')).toBeInTheDocument()
  expect(body).toEqual({ scan_schedule: '6h', items: [{ name: 'TV Shows', kind: 'shows', root_path: '/mnt/media/tv' }] })
  await waitFor(() => expect(scanned).toBe(true))
})

test('an import that could not add a folder stays open and says which one', async () => {
  stub(
    {
      '/api/v1/admin/fs': fsAt('/mnt/media'),
      [PREVIEW]: detection('collection', { path: '/mnt/media', name: 'media' }),
      '/api/v1/libraries': () => json({ items: [] }),
      '/api/v1/jobs': () => json({ items: [] }),
    },
    {
      'POST /api/v1/libraries/import': () =>
        json({ results: [
          { name: 'tv', root_path: '/mnt/media/tv', status: 'created', library: lib('n0', 'tv') },
          { name: 'movies', root_path: '/mnt/media/movies', status: 'failed', error: { code: 'permission_denied', message: 'Cannot read that folder.' } },
        ] }),
      'POST /api/v1/libraries/n0/scan': () => json({ id: 'job', kind: 'scan', state: 'queued' }, 202),
    },
  )
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  next(dialog)
  next(dialog)
  fireEvent.click(within(dialog).getByRole('button', { name: /^Add \d+ libraries$/ }))
  expect(await screen.findByRole('heading', { name: 'Added 1 library' })).toBeInTheDocument()
  expect(screen.getByText('Cannot read that folder.')).toBeInTheDocument()
  expect(screen.getByText(/1 could not be added/)).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Done' }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

test('a folder that has no video yet still asks for a name and type', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/mnt/new'),
    [PREVIEW]: detection('empty', { path: '/mnt/new', name: 'new' }),
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
    '/api/v1/jobs': () => json({ items: [] }),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  expect(within(dialog).getByText(/no video files in there yet/)).toBeInTheDocument()
  expect(within(dialog).getByRole('radio', { name: /Movies/ })).toBeChecked()
})

test('the wizard folder step lists a ".." row and a Back button that returns to the previous folder', async () => {
  stub({
    '/api/v1/admin/fs': () => json({ path: '/mnt/media', parent: '/mnt', entries: [{ name: 'anime', path: '/mnt/media/anime' }], truncated: false }),
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
    '/api/v1/jobs': () => json({ items: [] }),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  const dialog = await openAddForm()
  expect(await within(dialog).findByRole('button', { name: 'Parent folder' })).toHaveTextContent('..')
  fireEvent.click(within(dialog).getByRole('button', { name: 'anime' }))
  fireEvent.click(within(dialog).getByRole('button', { name: '← Back' }))
  expect(within(dialog).getByLabelText('Folder')).toHaveValue('/')
})

test('a folder that is already a library cannot be added again', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/srv/media'),
    [PREVIEW]: detection('library', { existing_library: { id: 'a', name: 'Films' } }),
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  const dialog = await openAddForm()
  await within(dialog).findByRole('button', { name: 'Parent folder' })
  next(dialog)
  expect(await within(dialog).findByText(/already the library “Films”/)).toBeInTheDocument()
  expect(within(dialog).queryByLabelText('Name')).not.toBeInTheDocument()
})

test('a library folder inside a collection is shown but cannot be chosen', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/mnt/media'),
    [PREVIEW]: detection('collection', {
      path: '/mnt/media', name: 'media',
      items: [candidate('films', { existing_library: { id: 'a', name: 'Films' } }), candidate('classics')],
    }),
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  const box = within(dialog).getByRole('checkbox', { name: 'Add films' })
  expect(box).toBeDisabled()
  expect(box).not.toBeChecked()
  expect(within(dialog).getByText(/Already the library “Films”/)).toBeInTheDocument()
  expect(within(dialog).getByRole('checkbox', { name: 'Add classics' })).toBeChecked()
})

test('one checkbox at the top of the list selects and clears every folder that can be added', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/mnt/media'),
    [PREVIEW]: detection('collection', {
      path: '/mnt/media', name: 'media',
      items: [candidate('films', { existing_library: { id: 'a', name: 'Films' } }), candidate('classics'), candidate('docs', { recommended: false })],
    }),
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  const all = within(dialog).getByRole('checkbox', { name: 'Select all' }) as HTMLInputElement
  expect(all.indeterminate).toBe(true)
  fireEvent.click(all)
  expect(within(dialog).getByRole('checkbox', { name: 'Add docs' })).toBeChecked()
  expect(within(dialog).getByRole('checkbox', { name: 'Add films' })).not.toBeChecked()
  expect(all).toBeChecked()
  fireEvent.click(all)
  expect(within(dialog).getByRole('checkbox', { name: 'Add classics' })).not.toBeChecked()
})

test('the folder stage says so, unprompted, when the open folder holds several libraries', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/mnt/media'),
    [PREVIEW]: detection('collection', { path: '/mnt/media', name: 'media' }),
    '/api/v1/libraries': () => json({ items: [] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  const dialog = await openAddForm()
  expect(await within(dialog).findByText(/A folder of 3 libraries detected/)).toBeInTheDocument()
})

test('clicking the empty part of a folder row ticks its box, but not on a disabled row', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/mnt/media'),
    [PREVIEW]: detection('collection', {
      path: '/mnt/media', name: 'media',
      items: [candidate('films', { existing_library: { id: 'a', name: 'Films' } }), candidate('docs', { recommended: false })],
    }),
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films')] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  fireEvent.click(within(dialog).getByText('/mnt/media/docs'))
  expect(within(dialog).getByRole('checkbox', { name: 'Add docs' })).toBeChecked()
  fireEvent.click(within(dialog).getByText('/mnt/media/docs'))
  expect(within(dialog).getByRole('checkbox', { name: 'Add docs' })).not.toBeChecked()
  fireEvent.click(within(dialog).getByText('/mnt/media/films'))
  expect(within(dialog).getByRole('checkbox', { name: 'Add films' })).not.toBeChecked()
})

test('the naming stage says what was detected, in plain words', async () => {
  stub({
    '/api/v1/admin/fs': fsAt('/srv/media'),
    [PREVIEW]: detection('library', { kind: 'movies', reason: '38 of 40 sampled folders hold only a few video files each (one folder per film)' }),
    '/api/v1/libraries': () => json({ items: [] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  const dialog = await openAddForm()
  await chooseFolder(dialog)
  expect(within(dialog).getByText(/We looked inside and detected that it's a Movie library\. 38 of 40 sampled folders hold only a few video files each \(one folder per film\)\. Change anything that is not right\./)).toBeInTheDocument()
})


test('the Lounge sharing switch saves lounge_sharing, and a rename alone leaves it out', async () => {
  stub(
    {
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { lounge_sharing: false })] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
    },
    { 'PATCH /api/v1/libraries/a': () => json(lib('a', 'Films', { lounge_sharing: true })) },
  )
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Edit library' }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit Films' })
  const sharing = within(dialog).getByRole('switch', { name: /Allow sharing in Lounge Rooms/ })
  expect(sharing).not.toBeChecked()
  fireEvent.click(sharing)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([, init]) => init?.method === 'PATCH')).toBe(true))
  const patch = vi.mocked(fetch).mock.calls.find(([, init]) => init?.method === 'PATCH')
  expect(JSON.parse(String(patch?.[1]?.body))).toEqual({ name: 'Films', scan_schedule: '6h', auto_metadata: true, lounge_sharing: true })
})

/** moss with a media folder set, whose folder browser answers per path; a path in `missing` is not found. */
function stubMediaDir(mediaDir: string, missing: string[] = []) {
  const asked: string[] = []
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const [path, query = ''] = String(url).split('?')
    if (path === '/api/v1/admin/config') {
      return json({ items: [{ key: 'KOWNIP_MEDIA_DIR', type: 'path', value: mediaDir, source: 'env', writable: true, restart_required: false, description: '' }] })
    }
    if (path === '/api/v1/admin/fs') {
      const at = new URLSearchParams(query).get('path') ?? '/'
      asked.push(at)
      if (missing.includes(at)) return json({ error: { code: 'path_not_found', message: 'not found' } }, 404)
      return json({ path: at, parent: at === '/' ? null : '/', entries: [], truncated: false })
    }
    if (path === '/api/v1/libraries') return json({ items: [lib('a', 'Films')] })
    if (path === '/api/v1/jobs') return json({ items: [] })
    return notFound()
  }))
  return asked
}

test('the wizard folder step opens at the media folder', async () => {
  const asked = stubMediaDir('/media')
  renderLibraries()
  const dialog = await openAddForm()
  await within(dialog).findByRole('button', { name: 'Parent folder' })
  expect(within(dialog).getByLabelText('Folder')).toHaveValue('/media')
  expect(asked).toEqual(['/media'])
})

test('the wizard folder step opens / and says why when the media folder is missing', async () => {
  stubMediaDir('/media', ['/media'])
  renderLibraries()
  const dialog = await openAddForm()
  expect(await within(dialog).findByText('Kownip cannot open the media folder /media. Showing / instead.')).toBeInTheDocument()
  expect(within(dialog).getByLabelText('Folder')).toHaveValue('/')
  expect(within(dialog).queryByRole('alert')).toBeNull()
})
