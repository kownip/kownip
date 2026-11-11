import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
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
const okResult = { found: 5, added: 5, updated: 0, unchanged: 0, restored: 0, removed: 0, purged: 0, failed: [] }

const countOf = (libraryId: string, values: { movies?: number; series?: number; seasons?: number; episodes?: number; size_bytes?: number; files?: number; unprobed?: number; unmatched?: number } = {}) => ({
  library_id: libraryId, movies: 0, series: 0, episodes: 0, files: 0, unprobed: 0, unmatched: 0, ...values,
})

const dashboard = (counts: unknown[] = []) => ({
  generated_at: hoursAgo(0.1),
  unavailable: [],
  health: { status: 'ok' },
  server: { version: 'dev', spec_version: '0.6.0', uptime_s: 100, started_at: hoursAgo(1) },
  jobs: { running: 0, recent: [] },
  activity: { dropped: 0, recent: [] },
  library_counts: counts,
})

/**
 * GET routes are keyed by path; other methods by "METHOD path". Handlers build a fresh Response
 * on every call, because a Response body can be read only once.
 */
function stub(
  routes: Record<string, () => Response>,
  handlers: Record<string, () => Response> = {},
) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url).split('?')[0] ?? ''
      const method = init?.method ?? 'GET'
      const handler = handlers[`${method} ${path}`] ?? (method === 'GET' ? routes[path] : undefined)
      return handler?.() ?? notFound()
    }),
  )
}

function renderLibraries() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath('/libraries')]}>
        <PagesMount />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const failedScan = scanJob('b', {
  ...okResult, added: 2, failed: [{ path: 'Dune (2021).mkv', message: 'failed to identify the file format' }],
})

const table = () => screen.getByRole('table', { name: 'Libraries' })
/** The row whose Library cell is this name. The name is plain text; the row itself is the control. */
const rowOf = (name: string) => within(table()).getByText(name).closest('tr')!
const nameCell = (name: string) => within(rowOf(name)).getAllByRole('cell')[0]!
const selectedIds = () =>
  within(table()).getAllByRole('row').slice(1)
    .filter((row) => row.hasAttribute('data-selected'))
    .map((row) => row.querySelector('.nm')?.textContent)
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

test('one table holds Movies and Shows with live counts, sizes and dashes for what does not apply', async () => {
  standard()
  renderLibraries()

  await screen.findByText('Films')
  expect(screen.getAllByRole('table')).toHaveLength(1)
  const table = screen.getByRole('table', { name: 'Libraries' })
  expect(within(table).getByRole('columnheader', { name: 'Kind' })).toBeInTheDocument()
  expect(within(table).getByRole('columnheader', { name: 'Items' })).toBeInTheDocument()
  expect(within(table).getByRole('columnheader', { name: 'Progress' })).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: /Stacked/ })).toBeNull()
  expect(screen.queryByRole('tab')).toBeNull()

  // Seasons, Episodes, Unmatched and Not probed start hidden; this test is about their values.
  fireEvent.click(screen.getByRole('button', { name: 'Table settings' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Show all columns' }))
  fireEvent.click(document.body)

  const films = rowOf('Films')
  expect(within(films).getByText('Movies')).toBeInTheDocument()
  expect(within(films).getByText('1,284')).toBeInTheDocument()
  expect(within(films).queryByText('1,400')).toBeNull()
  expect(within(films).getByText('12')).toBeInTheDocument()
  expect(within(films).getByText('3')).toBeInTheDocument()
  expect(within(films).getByText('4.5 GB')).toBeInTheDocument()
  expect(within(films).getByTitle('moss counts seasons only for show libraries')).toBeInTheDocument()
  expect(within(films).getByTitle('moss counts episodes only for show libraries')).toBeInTheDocument()

  const series = rowOf('Series')
  expect(within(series).getByText('Shows')).toBeInTheDocument()
  expect(within(series).getByText('142')).toBeInTheDocument()
  expect(within(series).getByText('9,870')).toBeInTheDocument()
  expect(within(series).getByText('7')).toBeInTheDocument()
  expect(within(series).getByText('11')).toBeInTheDocument()
  expect(within(series).getByText('1.5 TB')).toBeInTheDocument()

  const home = rowOf('Home videos')
  expect(within(home).getByText('Not scanned yet')).toBeInTheDocument()
  expect(within(home).getByText('Movies')).toBeInTheDocument()

  expect(screen.getByText('3 libraries')).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Filter libraries' })).toBeInTheDocument()
})

test('the column headers sort, ascending first and then the other way', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  const table = screen.getByRole('table', { name: 'Libraries' })
  const rows = () =>
    within(table).getAllByRole('row').slice(1).map((row) => row.querySelector('.nm')?.textContent)
  const header = (name: string) => within(table).getByRole('columnheader', { name })

  expect(header('Library')).toHaveAttribute('aria-sort', 'ascending')
  expect(header('Date added')).toBeInTheDocument()
  expect(within(table).getAllByText(/(Dec 31, 2025|Jan 1, 2026)/).length).toBeGreaterThan(0)
  expect(rows()).toEqual(['Films', 'Home videos', 'Series'])

  fireEvent.click(within(header('Library')).getByRole('button', { name: 'Library' }))
  expect(header('Library')).toHaveAttribute('aria-sort', 'descending')
  expect(rows()).toEqual(['Series', 'Home videos', 'Films'])

  fireEvent.click(within(header('Kind')).getByRole('button', { name: 'Kind' }))
  expect(header('Kind')).toHaveAttribute('aria-sort', 'ascending')
  expect(header('Library')).toHaveAttribute('aria-sort', 'none')
  expect(rows()).toEqual(['Films', 'Home videos', 'Series'])

  fireEvent.click(within(header('Kind')).getByRole('button', { name: 'Kind' }))
  expect(header('Kind')).toHaveAttribute('aria-sort', 'descending')
  expect(rows()).toEqual(['Series', 'Films', 'Home videos'])
})

test('Table settings keeps the checklist open, applies several toggles and remembers them', async () => {
  standard()
  const first = renderLibraries()
  await screen.findByText('Films')

  const header = (name: string) => within(screen.getByRole('table', { name: 'Libraries' }))
    .queryByRole('columnheader', { name })
  expect(header('Kind')).toBeInTheDocument()

  fireEvent.click(screen.getByRole('button', { name: 'Table settings' }))
  const menu = screen.getByRole('menu', { name: 'Table settings' })
  // Group labels are presentational, not menuitems.
  expect(within(menu).getByText('Columns')).toHaveAttribute('role', 'presentation')
  const kind = within(menu).getByRole('menuitemcheckbox', { name: 'Kind' })
  const items = within(menu).getByRole('menuitemcheckbox', { name: 'Items' })

  // A visible column is a highlighted row, not a tick; aria-checked carries the state.
  expect(kind).toHaveAttribute('aria-checked', 'true')
  expect(kind).toHaveClass('selected')
  expect(kind.querySelector('.check')).toBeNull()

  fireEvent.click(kind)
  expect(header('Kind')).toBeNull()
  expect(screen.getByRole('menu', { name: 'Table settings' })).toBeInTheDocument()
  expect(kind).toHaveAttribute('aria-checked', 'false')
  expect(kind).not.toHaveClass('selected')

  fireEvent.click(items)
  expect(header('Items')).toBeNull()
  expect(screen.getByRole('table', { name: 'Libraries' }).querySelectorAll('td.kind')).toHaveLength(0)
  expect(screen.getByRole('menu', { name: 'Table settings' })).toBeInTheDocument()
  expect(items).toHaveFocus()
  expect(items).toHaveAttribute('aria-checked', 'false')

  // The trigger reads the changed state out loud, not only the panel.
  const busy = screen.getByRole('button', { name: /^Table settings: 6 of 11 columns hidden/ })
  expect(busy).toHaveClass('on')
  expect(busy).not.toHaveAttribute('title')
  expect(busy.querySelector('.tip')).toHaveTextContent('Table settings: 6 of 11 columns hidden')

  fireEvent.click(document.body)
  expect(screen.queryByRole('menu')).toBeNull()

  first.unmount()
  renderLibraries()
  await screen.findByText('Films')
  expect(header('Kind')).toBeNull()
  expect(header('Items')).toBeNull()

  fireEvent.click(screen.getByRole('button', { name: /^Table settings/ }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Show all columns' }))
  expect(header('Kind')).toBeInTheDocument()
  expect(header('Items')).toBeInTheDocument()
  // Every column on is a change from the defaults (four start hidden), so the marker stays.
  expect(screen.getByRole('button', { name: 'Table settings: 0 of 11 columns hidden' })).toHaveClass('on')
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
  const table = screen.getByRole('table', { name: 'Libraries' })
  expect(within(table).getByText('Series')).toBeInTheDocument()
  expect(within(table).queryByText('Films')).toBeNull()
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
  expect(screen.queryByRole('table')).toBeNull()
  expect(screen.queryByText(/No movies libraries/)).toBeNull()
})

test('Get info opens a read-only drawer with details and counts, not an edit form or remove action', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Series')
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Series' }))
  fireEvent.click(within(screen.getByRole('menu', { name: 'Actions for Series' })).getByRole('menuitem', { name: 'Get info…' }))

  const dialog = await screen.findByRole('dialog', { name: 'Series' })
  expect(within(dialog).getByRole('heading', { name: 'Details' })).toBeInTheDocument()
  expect(within(dialog).getByRole('heading', { name: 'Counts' })).toBeInTheDocument()
  expect(within(dialog).getByText('Shows')).toBeInTheDocument()
  expect(within(dialog).getByText('/media/b')).toBeInTheDocument()
  expect(within(dialog).getByText('6 h')).toBeInTheDocument()
  expect(within(dialog).getByText('Created')).toBeInTheDocument()
  expect(within(dialog).getByText('Storage type')).toBeInTheDocument()
  expect(within(dialog).getByText('local')).toBeInTheDocument()
  expect(within(dialog).getByText('142')).toBeInTheDocument()
  expect(within(dialog).getByText('9,870')).toBeInTheDocument()
  expect(within(dialog).getByText('9,900')).toBeInTheDocument()
  expect(within(dialog).getByText('7')).toBeInTheDocument()
  expect(within(dialog).getByText('5')).toBeInTheDocument()
  expect(within(dialog).getByText('11')).toBeInTheDocument()
  expect(within(dialog).getByText('1.5 TB')).toBeInTheDocument()

  // Read-only: no form controls, no edit or remove paths, and no failed-files/jobs duplication.
  expect(within(dialog).queryByRole('textbox')).toBeNull()
  expect(within(dialog).queryByRole('combobox')).toBeNull()
  expect(within(dialog).queryByRole('button', { name: 'Save' })).toBeNull()
  expect(within(dialog).queryByRole('button', { name: 'Remove library' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Failed files' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Jobs' })).toBeNull()
})

test('the edit drawer holds only the editable form, with no details, counts, jobs or remove section', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.click(screen.getByRole('button', { name: 'Actions for Films' }))
  fireEvent.click(within(screen.getByRole('menu', { name: 'Actions for Films' })).getByRole('menuitem', { name: 'Edit library' }))

  const dialog = await screen.findByRole('dialog', { name: 'Edit Films' })
  expect(within(dialog).getByLabelText('Name')).toHaveValue('Films')
  expect(within(dialog).getByLabelText(/Scan interval/)).toHaveValue('21600')
  expect(within(dialog).getByLabelText('Kind')).toHaveAttribute('readonly')
  expect(within(dialog).getByLabelText('Root path')).toHaveAttribute('readonly')
  expect(within(dialog).getByText(/moss fixes the kind and root path at creation/)).toBeInTheDocument()
  expect(within(dialog).getByRole('button', { name: 'Save' })).toBeInTheDocument()

  expect(within(dialog).queryByRole('heading', { name: 'Details' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Counts' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Failed files' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Jobs' })).toBeNull()
  expect(within(dialog).queryByRole('heading', { name: 'Remove' })).toBeNull()
  expect(within(dialog).queryByText('Last scan')).toBeNull()
  expect(within(dialog).queryByRole('button', { name: 'Remove library' })).toBeNull()
  expect(dialog.querySelectorAll('.drawer-section')).toHaveLength(1)
})

test('the bottom panels follow the last opened row and have no glass pane', async () => {
  standard()
  renderLibraries()
  const panel = await screen.findByRole('region', { name: 'Activity' })
  expect(within(panel).getByRole('heading', { name: 'Activity' })).toBeInTheDocument()
  expect(await within(panel).findByText('Dune (2021).mkv')).toBeInTheDocument()
  // Series is the default (it has failed files), so the Series scan is here and Films is not.
  expect(within(panel).getByText('2 added · 0 removed')).toBeInTheDocument()
  expect(within(panel).queryByText('5 added · 0 removed')).toBeNull()
  expect(within(panel).getByText('Succeeded')).toBeInTheDocument()
  expect(within(panel).getByText('Failed files')).toBeInTheDocument()
  expect(panel).not.toHaveClass('glass')
  expect(screen.getByRole('region', { name: 'Jobs' })).not.toHaveClass('glass')

  enterSelectMode()
  fireEvent.click(nameCell('Films'))
  const films = await screen.findByRole('region', { name: 'Activity' })
  expect(within(films).getByText('The last Films scan had no failed files.')).toBeInTheDocument()
  expect(within(films).getByText('5 added · 0 removed')).toBeInTheDocument()
  expect(within(films).queryByText('2 added · 0 removed')).toBeNull()
})

test('activity lists only the selected library’s jobs, with state and result figures', async () => {
  const metadata = {
    id: 'meta-b', kind: 'metadata', key: 'b', state: 'running', started_at: hoursAgo(0.1),
    tasks: { total: 100, done: 40, failed: 0 },
    progress: { done: 40, total: 100 },
  }
  const failedJob = {
    id: 'fail-b', kind: 'scan', key: 'b', state: 'failed', started_at: hoursAgo(1), finished_at: hoursAgo(0.9),
    tasks: { total: 1, done: 0, failed: 1 },
    error: 'root path vanished',
  }
  stub({
    '/api/v1/libraries': () => json({ items: [
      lib('a', 'Films', { last_scan_at: hoursAgo(2) }),
      lib('b', 'Series', { kind: 'shows', last_scan_at: hoursAgo(2) }),
    ] }),
    '/api/v1/jobs': () => json({ items: [scanJob('a', { ...okResult, added: 7 }), failedJob, metadata] }),
    '/api/v1/libraries/a/scan': () => json(scanJob('a', okResult)),
    '/api/v1/libraries/b/scan': () => json(failedScan),
  })
  renderLibraries()
  await screen.findByText('Films')
  enterSelectMode()
  fireEvent.click(nameCell('Series'))

  const panel = await screen.findByRole('region', { name: 'Activity' })
  expect(within(panel).getByText('Shows · 2 events')).toBeInTheDocument()
  expect(within(panel).getByText('Metadata refresh')).toBeInTheDocument()
  expect(within(panel).getByText('Running')).toBeInTheDocument()
  expect(within(panel).getByText(/40 of 100 matched · started/)).toBeInTheDocument()
  expect(within(panel).getAllByText('Scan')).toHaveLength(1)
  expect(within(panel).getByText('Failed')).toBeInTheDocument()
  expect(within(panel).getByText('root path vanished')).toBeInTheDocument()
  // Films' scan result never appears in the selected library's feed.
  expect(within(panel).queryByText('7 added · 0 removed')).toBeNull()
  // The failed files from Series' latest scan stay visible, once.
  expect(within(panel).getAllByText('Dune (2021).mkv')).toHaveLength(1)
  expect(within(panel).getByText('Failed files')).toBeInTheDocument()
})

test('activity says when the selected library has no jobs yet', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(2) })] }),
    '/api/v1/jobs': () => json({ items: [] }),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  await screen.findByText('Films')
  const panel = await screen.findByRole('region', { name: 'Activity' })
  expect(within(panel).getByText('No jobs for this library yet.')).toBeInTheDocument()
  expect(within(panel).getByText('The last Films scan had no failed files.')).toBeInTheDocument()
})

test('activity waits for the jobs call instead of claiming it is not loaded', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(2) })] }),
    // Jobs never answer: the panel must wait, not read the missing list as a failure.
    '/api/v1/jobs': () => new Promise<Response>(() => {}) as unknown as Response,
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  await screen.findByText('Films')
  const panel = screen.getByRole('region', { name: 'Activity' })
  expect(within(panel).queryByText('Activity is not loaded.')).toBeNull()
  expect(within(panel).queryByText('Pick a library to see its activity.')).toBeNull()
  expect(panel.querySelector('.sk')).not.toBeNull()
})

test('activity says it is not loaded when the jobs call failed', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(2) })] }),
    '/api/v1/jobs': () => json({ error: { code: 'internal', message: 'boom' } }, 500),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  await screen.findByText('Films')
  expect(await screen.findByText('Activity is not loaded.')).toBeInTheDocument()
})

test('outside select mode a plain row click opens the library page, and Enter opens it too', async () => {
  standard()
  const first = renderLibraries()
  await screen.findByText('Films')

  // A click on the row opens the library page; it does not select.
  fireEvent.click(nameCell('Home videos'))
  expect(await screen.findByRole('heading', { name: 'Home videos', level: 1 })).toBeInTheDocument()
  expect(screen.queryByRole('table', { name: 'Libraries' })).toBeNull()
  first.unmount()

  renderLibraries()
  await screen.findByText('Films')
  const row = rowOf('Films')
  row.focus()
  fireEvent.keyDown(row, { key: 'Enter' })
  expect(await screen.findByRole('heading', { name: 'Films', level: 1 })).toBeInTheDocument()
})

test('in select mode a click toggles a row and Space toggles the focused row', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  expect(rowOf('Films')).not.toHaveAttribute('data-selected')
  fireEvent.click(nameCell('Films'))
  expect(rowOf('Films')).toHaveAttribute('data-selected')
  expect(within(rowOf('Films')).getByText('Selected')).toBeInTheDocument()
  expect(screen.getByText('1 selected')).toBeInTheDocument()

  fireEvent.click(nameCell('Films'))
  expect(rowOf('Films')).not.toHaveAttribute('data-selected')
  expect(within(rowOf('Films')).queryByText('Selected')).toBeNull()
  expect(screen.getByText('0 selected')).toBeInTheDocument()
  // Deselecting the last row does not leave the mode.
  expect(bulkButton('Select all 3 libraries')).toBeInTheDocument()

  const row = rowOf('Films')
  row.focus()
  fireEvent.keyDown(row, { key: ' ' })
  expect(rowOf('Films')).toHaveAttribute('data-selected')
  // Enter is still the open action, even in select mode.
  fireEvent.keyDown(row, { key: 'Enter' })
  expect(await screen.findByRole('heading', { name: 'Films', level: 1 })).toBeInTheDocument()
})

test('shift-click selects the visible range from the last plain click', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(nameCell('Films'))
  // Shift-clicking the anchor row itself keeps it selected rather than toggling it off.
  fireEvent.click(nameCell('Films'), { shiftKey: true })
  expect(selectedIds()).toEqual(['Films'])

  // A shift-click from the anchor adds every row up to the target.
  fireEvent.click(nameCell('Series'), { shiftKey: true })
  expect(selectedIds()).toEqual(['Films', 'Home videos', 'Series'])

  // The anchor stays put on a shift-click; a plain click elsewhere starts a new range.
  fireEvent.click(nameCell('Home videos'))
  expect(selectedIds()).toEqual(['Films', 'Series'])
  fireEvent.click(nameCell('Films'), { shiftKey: true })
  expect(selectedIds()).toEqual(['Films', 'Home videos', 'Series'])
})

test('a shift-click with no anchor starts the range for the next shift-click', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  // No plain click first: the shift-click toggles and becomes the anchor, so a second one extends.
  fireEvent.click(nameCell('Films'), { shiftKey: true })
  expect(selectedIds()).toEqual(['Films'])
  fireEvent.click(nameCell('Series'), { shiftKey: true })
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
  fireEvent.click(nameCell('Films'))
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
  fireEvent.click(screen.getByRole('button', { name: 'Table settings' }))
  expect(screen.getByRole('menu', { name: 'Table settings' })).toBeInTheDocument()
  fireEvent.keyDown(screen.getByRole('menu', { name: 'Table settings' }), { key: 'Escape' })
  expect(screen.queryByRole('menu')).toBeNull()
  expect(bulkButton('Select all 3 libraries')).toBeInTheDocument()

  fireEvent.keyDown(document.body, { key: 'Escape' })
  expect(bulkButton('Select mode')).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: /^Scan/ })).toBeNull()
})

test('a filter or search prunes the selection and sorting does not', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  fireEvent.click(bulkButton('Select all 3 libraries'))
  expect(selectedIds()).toEqual(['Films', 'Home videos', 'Series'])

  fireEvent.click(screen.getByRole('table', { name: 'Libraries' }).querySelector('thead button')!)
  expect(selectedIds()).toHaveLength(3)

  fireEvent.click(screen.getByRole('button', { name: 'Filter libraries' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: /^Failed files \(1\)/ }))
  expect(selectedIds()).toEqual(['Series'])
  expect(screen.getByText('1 selected')).toBeInTheDocument()

  fireEvent.click(screen.getByRole('button', { name: 'Filter: Failed files' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: /^All libraries/ }))
  fireEvent.change(within(screen.getByRole('search')).getByRole('searchbox'), { target: { value: '/media/a' } })
  // Select mode was entered with select all, so pruning the last row does not leave it.
  expect(screen.getByText('0 selected')).toBeInTheDocument()
  expect(screen.getByRole('button', { name: /^Scan 0 selected/ })).toBeDisabled()
  fireEvent.click(screen.getByRole('button', { name: 'Leave select mode' }))
  expect(screen.queryByText('0 selected')).toBeNull()
  expect(screen.queryByRole('button', { name: /^Scan \d/ })).toBeNull()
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
  const settings = within(toolbar).getByRole('button', { name: 'Table settings' })
  const actions = within(toolbar).getByRole('button', { name: 'Actions' })

  const follows = (first: Element, second: Element) =>
    Boolean(first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING)
  expect(follows(count, selectMode)).toBe(true)
  expect(follows(selectMode, add)).toBe(true)
  expect(follows(add, filter)).toBe(true)
  expect(follows(filter, settings)).toBe(true)
  expect(follows(settings, actions)).toBe(true)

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

  fireEvent.click(nameCell('Films'))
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
  hasTip(button('Table settings'), 'Table settings')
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

  fireEvent.click(button('Table settings'))
  fireEvent.click(within(screen.getByRole('menu', { name: 'Table settings' })).getByRole('menuitemcheckbox', { name: 'Kind' }))
  fireEvent.click(document.body)
  hasTip(button('Table settings: 5 of 11 columns hidden'), 'Table settings: 5 of 11 columns hidden')
})

test('double-click opens the edit drawer without navigating or toggling the selection twice', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')

  enterSelectMode()
  const cell = nameCell('Films')
  fireEvent.click(cell, { detail: 1 })
  fireEvent.click(cell, { detail: 2 })
  fireEvent.doubleClick(rowOf('Films'))

  expect(await screen.findByRole('dialog', { name: 'Edit Films' })).toBeInTheDocument()
  expect(screen.getByRole('table', { name: 'Libraries' })).toBeInTheDocument()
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
  fireEvent.click(nameCell('Films'))
  fireEvent.click(nameCell('Series'), { shiftKey: true })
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
  fireEvent.click(nameCell('Films'))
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
  fireEvent.click(nameCell('Films'))
  fireEvent.click(nameCell('Series'), { shiftKey: true })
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
  fireEvent.click(nameCell('Films'))
  fireEvent.click(nameCell('Home videos'), { shiftKey: true })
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

test('the row menu lists its actions in order with one divider before Get info', async () => {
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
    'separator',
    'Get info…',
    'Edit library',
    'Remove library',
  ])

  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Get info…' }))
  const dialog = await screen.findByRole('dialog', { name: 'Films' })
  expect(within(dialog).getByText('/media/a')).toBeInTheDocument()
  expect(screen.getByRole('table', { name: 'Libraries' }).querySelector('tr[data-selected]')).toBeNull()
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
    'Cancel job',
    'separator',
    'Get info…',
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
  expect(await screen.findByRole('heading', { name: 'Films', level: 1 })).toBeInTheDocument()
  expect(screen.queryByRole('table', { name: 'Libraries' })).toBeNull()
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
  fireEvent.click(nameCell('Films'))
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
  fireEvent.click(nameCell('Films'))
  fireEvent.click(nameCell('Series'))
  fireEvent.click(bulkButton('Remove 2 selected libraries'))
  fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Remove 2 libraries' }))

  const dialog = await screen.findByRole('alertdialog', { name: 'Remove 1 library?' })
  expect(within(dialog).getByRole('alert')).toHaveTextContent('A job is running for this library. Cancel it before removing the library.')
  expect(within(dialog).getAllByText('Series').length).toBeGreaterThan(0)
  expect(await screen.findByText(/Removed 1 library\. 1 library failed: A job is running/)).toBeInTheDocument()
  expect(rowOf('Series')).toHaveAttribute('data-selected')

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
  expect(confirm.closest('.confirm-layer')).toHaveClass('page')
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

  expect(within(dialog).getByLabelText('Kind')).toHaveAttribute('readonly')
  expect(within(dialog).getByLabelText('Root path')).toHaveAttribute('readonly')
  fireEvent.change(within(dialog).getByLabelText('Name'), { target: { value: 'Films renamed' } })
  fireEvent.change(within(dialog).getByLabelText(/Scan interval/), { target: { value: '86400' } })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }))

  await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([, init]) => init?.method === 'PATCH')).toBe(true))
  expect(patched).toBe(true)
  expect(await screen.findByText('Library saved.')).toBeInTheDocument()
  // The PATCH is one body with every editable field, leaving a library's auto_metadata untouched.
  const patch = vi.mocked(fetch).mock.calls.find(([, init]) => init?.method === 'PATCH')
  expect(JSON.parse(String(patch?.[1]?.body))).toEqual({
    name: 'Films renamed', scan_interval_s: 86400, auto_metadata: true,
  })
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
  expect(patchBody(0)).toEqual({ name: 'Films', scan_interval_s: 21600, auto_metadata: false })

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
  expect(patchBody(1)).toEqual({ name: 'Home videos', scan_interval_s: 21600, auto_metadata: true })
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
  const jobs = screen.getByRole('region', { name: 'Jobs' })
  expect(await within(jobs).findByText('Probing · 4 of 10 done')).toBeInTheDocument()
})

test('moss unreachable on first load shows an error with a retry', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('network') }))
  renderLibraries()
  expect(await screen.findByText("Couldn't load libraries. Is moss running?")).toBeInTheDocument()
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
  expect(within(await screen.findByRole('region', { name: 'Activity' })).getByText('Pick a library to see its activity.')).toBeInTheDocument()
  await waitFor(() => expect(screen.getByText('No jobs since moss started.')).toBeInTheDocument())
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
  if (values.interval !== undefined) fireEvent.change(within(dialog).getByLabelText(/Scan interval/), { target: { value: values.interval } })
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
  await walkAddForm(dialog, { name: '  Documentaries  ', interval: '86400' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Add library' }))
  await waitFor(() => expect(posted).toBe(true))
  expect(lastPost()).toEqual({
    name: 'Documentaries',
    kind: 'shows',
    root_path: '/srv/media/documentaries',
    scan_interval_s: 86400,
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
      '/api/v1/admin/fs': fsAt('/media/shows'),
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
  // typing moves the list after a short pause; Next works once moss has confirmed the typed folder
  await waitFor(() => {
    const button = within(dialog).queryByRole('button', { name: 'Next' })
    if (button && !within(dialog).queryByRole('heading', { name: 'What do you want to call it?' })) fireEvent.click(button)
    expect(within(dialog).getByRole('heading', { name: 'What do you want to call it?' })).toBeInTheDocument()
  })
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
  let body: { items: { name: string; kind: string; root_path: string }[]; scan_interval_s: number } | undefined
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
  await within(dialog).findByText('Added 1 library')
  expect(body).toEqual({ scan_interval_s: 21600, items: [{ name: 'TV Shows', kind: 'shows', root_path: '/mnt/media/tv' }] })
  await waitFor(() => expect(scanned).toBe(true))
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

test('the header search filters by name and path', async () => {
  standard()
  renderLibraries()
  await screen.findByText('Films')
  fireEvent.change(within(screen.getByRole('search')).getByRole('searchbox'), { target: { value: '/media/c' } })
  expect(screen.queryByText('Films')).toBeNull()
  expect(screen.getByText('Home videos')).toBeInTheDocument()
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

/**
 * Like `stub`, but a GET `/api/v1/libraries/{id}/files` is answered by `files(id, { state, after })`,
 * because the pagination cursor lives in the query, not the path. Other method-path pairs work like
 * `stub`'s `handlers`. Each files call takes a tick, so the clock moves between pages the way the
 * network moves it, and a refetch that follows one never keeps its timestamp.
 */
function stubFiles(
  routes: Record<string, () => Response>,
  files: (id: string, q: { state: string; after?: string }) => Response | Promise<Response>,
  handlers: Record<string, (url: string, init?: RequestInit) => Response | Promise<Response>> = {},
) {
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const [path = '', query = ''] = String(url).split('?')
    const method = init?.method ?? 'GET'
    const handler = handlers[`${method} ${path}`]
    if (handler) return handler(String(url), init)
    const match = /^\/api\/v1\/libraries\/([^/]+)\/files$/.exec(path)
    if (method === 'GET' && match) {
      const q = Object.fromEntries(new URLSearchParams(query))
      await new Promise((r) => setTimeout(r, 1))
      return files(match[1]!, { state: q.state ?? 'unprobed', after: q.after })
    }
    return method === 'GET' ? routes[path]?.() ?? notFound() : notFound()
  }))
}

/** What the page asked the files endpoint for, cursor included: the calls are the pagination's record. */
interface FilesCall {
  library: string
  state: string
  limit: string
  after?: string
}
const filesCalls = (): FilesCall[] =>
  vi.mocked(fetch).mock.calls
    .filter(([u, init]) => /\/libraries\/[^/]+\/files/.test(String(u)) && (init?.method ?? 'GET') === 'GET')
    .map(([u]) => String(u))
    .map((url) => {
      const params = new URLSearchParams(url.split('?')[1] ?? '')
      const library = /\/libraries\/([^/]+)\/files/.exec(url)?.[1] ?? ''
      return {
        library,
        state: params.get('state') ?? 'unprobed',
        limit: params.get('limit') ?? '100',
        ...(params.has('after') ? { after: params.get('after')! } : {}),
      }
    })

/** The activity panel, where the files lists live. */
const activity = () => screen.getByRole('region', { name: 'Activity' })
/** The files list with this label, inside the current activity panel. */
const fileList = (label: string) => within(activity()).getByRole('list', { name: label })

/** Static library and jobs routes for a page whose only library is the one under test. */
const oneLibraryStubs = (libraryId: string) => ({
  '/api/v1/libraries': () => json({ items: [lib(libraryId, 'Films', { last_scan_at: hoursAgo(3) })] }),
  '/api/v1/jobs': () => json({ items: [] }),
  [`/api/v1/libraries/${libraryId}/scan`]: notFound,
})

const file = (id: string, path: string, extra: object = {}) => ({ id, path, size_bytes: 1024, state: 'unprobed', ...extra })

test('the activity panel counts and lists the unprobed and failed files next to the last scan', async () => {
  stubFiles(
    oneLibraryStubs('a'),
    (id, q) => {
      if (id !== 'a') return notFound()
      if (q.state === 'failed') return json({
        items: [file('x1', 'Extras/behind the scenes.mkv', { state: 'failed', error: 'no codec could be found', task_id: 't1', attempts: 2 })],
        total: 1,
      })
      return q.after
        ? json({ items: [file('f3', 'Season 1/s01e03.mkv')], total: 3 })
        : json({ items: [file('f1', 'Season 1/s01e01.mkv'), file('f2', 'Season 1/s01e02.mkv')], total: 3, next_after: 'Season 1/s01e02.mkv' })
    },
  )
  renderLibraries()
  await screen.findByText('Films')

  expect(await within(activity()).findByRole('heading', { name: 'Unprobed files 3' })).toBeInTheDocument()
  expect(await within(activity()).findByRole('heading', { name: 'Failed files 1' })).toBeInTheDocument()
  expect(within(activity()).getByText('Includes files whose probe failed.')).toBeInTheDocument()

  const unprobed = fileList('Unprobed files')
  expect(within(unprobed).getByText('Season 1/s01e01.mkv')).toBeInTheDocument()
  expect(within(unprobed).getByText('Season 1/s01e02.mkv')).toBeInTheDocument()
  // Page two is not rendered until the button asks for it.
  expect(within(unprobed).queryByText('Season 1/s01e03.mkv')).toBeNull()
  // Only the failed files can be probed again.
  expect(within(unprobed).queryByRole('button', { name: 'Retry probe' })).toBeNull()

  const failed = fileList('Failed files')
  expect(within(failed).getByText('Extras/behind the scenes.mkv')).toBeInTheDocument()
  expect(within(failed).getByText('no codec could be found')).toBeInTheDocument()
  expect(within(failed).getByRole('button', { name: 'Retry probe' })).toBeInTheDocument()

  expect(within(activity()).getByRole('button', { name: 'Show more unprobed files' })).toBeInTheDocument()
  expect(within(activity()).queryByRole('button', { name: 'Show more failed files' })).toBeNull()
  // The last scan's own failures stay beside the live lists.
  expect(within(activity()).getByRole('heading', { name: 'Last scan failures 0' })).toBeInTheDocument()
  expect(within(activity()).getByText('The last Films scan had no failed files.')).toBeInTheDocument()
})

test('Show more walks the unprobed pages with the opaque cursor moss handed back', async () => {
  stubFiles(
    oneLibraryStubs('a'),
    (id, q) => {
      if (id !== 'a') return notFound()
      if (q.state === 'failed') return json({ items: [], total: 0 })
      return q.after === 'Season 1/s01e02.mkv'
        ? json({ items: [file('f3', 'Season 1/s01e03.mkv')], total: 3 })
        : json({ items: [file('f1', 'Season 1/s01e01.mkv'), file('f2', 'Season 1/s01e02.mkv')], total: 3, next_after: 'Season 1/s01e02.mkv' })
    },
  )
  const unprobedCalls = () => filesCalls().filter((call) => call.state === 'unprobed')
  renderLibraries()
  await screen.findByText('Films')
  await screen.findByText('Season 1/s01e01.mkv')
  // The first page asks for one bounded page and no cursor.
  expect(unprobedCalls()).toEqual([{ library: 'a', state: 'unprobed', limit: '100' }])

  fireEvent.click(within(activity()).getByRole('button', { name: 'Show more unprobed files' }))
  await within(fileList('Unprobed files')).findByText('Season 1/s01e03.mkv')

  // All three now show, and the next cursor is the last page's own next_after.
  expect(within(fileList('Unprobed files')).getAllByRole('listitem')).toHaveLength(3)
  expect(within(activity()).queryByRole('button', { name: 'Show more unprobed files' })).toBeNull()
  // Page two was asked for with the cursor exactly as it was received.
  expect(unprobedCalls()).toEqual([
    { library: 'a', state: 'unprobed', limit: '100' },
    { library: 'a', state: 'unprobed', limit: '100', after: 'Season 1/s01e02.mkv' },
  ])
})

test('an unloadable files list says so, and its own retry fills it without the other one', async () => {
  const failing = { unprobed: true, failed: true }
  stubFiles(
    oneLibraryStubs('a'),
    (id, q) => {
      if (id !== 'a') return notFound()
      if (q.state === 'failed' ? failing.failed : failing.unprobed) {
        return json({ error: { code: 'internal', message: 'boom' } }, 500)
      }
      return q.state === 'failed'
        ? json({ items: [], total: 0 })
        : json({ items: [file('f1', 'Season 1/s01e01.mkv')], total: 1 })
    },
  )
  renderLibraries()
  await screen.findByText('Films')

  // Each list reports its own failure; alerts speak to screen readers, text to the test.
  expect(await screen.findByText(/Couldn't load unprobed files/)).toBeInTheDocument()
  expect(within(activity()).getByText(/Couldn't load failed files/)).toBeInTheDocument()
  // No list, so no pagination either: the retry stands alone.
  expect(within(activity()).queryByRole('button', { name: 'Show more unprobed files' })).toBeNull()

  failing.unprobed = false
  const alert = within(activity()).getByText(/Couldn't load unprobed files/)
  fireEvent.click(within(alert).getByRole('button', { name: 'Retry' }))
  expect(await screen.findByText('Season 1/s01e01.mkv')).toBeInTheDocument()
  expect(within(fileList('Unprobed files')).queryByText(/Couldn't load unprobed files/)).toBeNull()
  // The failed list keeps its own error until its own retry.
  expect(within(activity()).getByText(/Couldn't load failed files/)).toBeInTheDocument()
})

test('a missed deeper page is reported and its next attempt joins onto the first page', async () => {
  const broken = { page2: true }
  stubFiles(
    oneLibraryStubs('a'),
    (id, q) => {
      if (id !== 'a') return notFound()
      if (q.state === 'failed') return json({ items: [], total: 0 })
      if (q.after) {
        return broken.page2 ? json({ error: { code: 'internal', message: 'boom' } }, 500) : json({ items: [file('f3', 'Season 1/s01e03.mkv')], total: 3 })
      }
      return json({ items: [file('f1', 'Season 1/s01e01.mkv'), file('f2', 'Season 1/s01e02.mkv')], total: 3, next_after: 'Season 1/s01e02.mkv' })
    },
  )
  renderLibraries()
  await screen.findByText('Season 1/s01e01.mkv')

  const showMore = () => within(activity()).getByRole('button', { name: 'Show more unprobed files' })
  fireEvent.click(showMore())
  // The one button is the only traffic light while the page is out.
  expect(showMore()).toBeDisabled()
  expect(await screen.findByText("Couldn't load more unprobed files.")).toBeInTheDocument()

  // The first page survived the failure, and asking again lands the page that was missed.
  expect(within(fileList('Unprobed files')).getByText('Season 1/s01e01.mkv')).toBeInTheDocument()
  broken.page2 = false
  fireEvent.click(showMore())
  expect(await within(fileList('Unprobed files')).findByText('Season 1/s01e03.mkv')).toBeInTheDocument()
  expect(within(fileList('Unprobed files')).getAllByRole('listitem')).toHaveLength(3)
  expect(screen.queryByText("Couldn't load more unprobed files.")).toBeNull()
})

test('selecting another library swaps both file lists and drops the old library from them', async () => {
  stubFiles(
    {
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films'), lib('b', 'Series', { kind: 'shows' })] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
      '/api/v1/libraries/b/scan': notFound,
    },
    (id, q) => {
      if (id !== 'a' && id !== 'b') return notFound()
      if (q.state === 'failed') return json({ items: [], total: 0 })
      return json({ items: [file(`f-${id}`, id === 'a' ? 'Season 1/s01e01.mkv' : 'Season 2/s02e01.mkv')], total: 1 })
    },
  )
  renderLibraries()
  await screen.findByText('Films')
  await screen.findByText('Season 1/s01e01.mkv')

  // The panel follows the table as the activity tests above do.
  enterSelectMode()
  fireEvent.click(nameCell('Series'))
  await screen.findByText('Season 2/s02e01.mkv')
  expect(within(fileList('Unprobed files')).queryByText('Season 1/s01e01.mkv')).toBeNull()
  // The failed list asks its own state of the new library and finds nothing to show.
  expect(within(activity()).getByText('No failed files.')).toBeInTheDocument()
  expect(new Set(filesCalls().map((call) => call.library))).toEqual(new Set(['a', 'b']))
})

test('a deeper page that lands after a library switch never leaks into the new library', async () => {
  let releasePage: (() => void) | undefined
  const pageGate = new Promise<void>((resolve) => { releasePage = resolve })
  let releaseReturn: (() => void) | undefined
  const returnGate = new Promise<void>((resolve) => { releaseReturn = resolve })
  let filmsFirstPages = 0
  stubFiles(
    {
      '/api/v1/libraries': () => json({ items: [lib('a', 'Films'), lib('b', 'Series', { kind: 'shows' })] }),
      '/api/v1/jobs': () => json({ items: [] }),
      '/api/v1/libraries/a/scan': notFound,
      '/api/v1/libraries/b/scan': notFound,
    },
    async (id, q) => {
      if (id !== 'a' && id !== 'b') return notFound()
      if (q.state === 'failed') return json({ items: [], total: 0 })
      if (id === 'b') return json({ items: [file('fb', 'Season 2/s02e01.mkv')], total: 1 })
      if (q.after) {
        // Films' second page is still out when the reader moves on.
        await pageGate
        return json({ items: [file('f3', 'Season 1/s01e03.mkv')], total: 3 })
      }
      // The second first page is the return visit: hold its refresh so the moment before it lands,
      // with only the cached first page on screen, can be checked.
      filmsFirstPages += 1
      if (filmsFirstPages > 1) await returnGate
      return json({ items: [file('f1', 'Season 1/s01e01.mkv'), file('f2', 'Season 1/s01e02.mkv')], total: 3, next_after: 'Season 1/s01e02.mkv' })
    },
  )
  renderLibraries()
  await screen.findByText('Season 1/s01e01.mkv')
  fireEvent.click(within(activity()).getByRole('button', { name: 'Show more unprobed files' }))
  await waitFor(() => expect(within(activity()).getByRole('button', { name: 'Show more unprobed files' })).toBeDisabled())

  enterSelectMode()
  fireEvent.click(nameCell('Series'))
  await screen.findByText('Season 2/s02e01.mkv')

  // The old page resolves after the switch: it belongs to Films, so Series' list ignores it.
  await act(async () => { releasePage?.() })
  await waitFor(() => expect(filesCalls().some((call) => call.library === 'a' && call.after)).toBe(true))
  expect(within(fileList('Unprobed files')).queryByText('Season 1/s01e03.mkv')).toBeNull()
  expect(within(fileList('Unprobed files')).getByText('Season 2/s02e01.mkv')).toBeInTheDocument()
  expect(within(fileList('Unprobed files')).getAllByRole('listitem')).toHaveLength(1)

  // Coming back to Films starts it over. Its cached first page paints at once while the refresh for it
  // is still out, and in that gap nothing stacked behind it may appear: no page three, just the two
  // known files.
  fireEvent.click(nameCell('Films'))
  expect(within(fileList('Unprobed files')).getByText('Season 1/s01e01.mkv')).toBeInTheDocument()
  expect(within(fileList('Unprobed files')).queryByText('Season 1/s01e03.mkv')).toBeNull()
  expect(within(fileList('Unprobed files')).getAllByRole('listitem')).toHaveLength(2)
  await waitFor(() => expect(filmsFirstPages).toBe(2))
  await act(async () => { releaseReturn?.() })

  // Once the fresh first page lands, the page stacked behind it is gone for good.
  await screen.findByText('Season 1/s01e01.mkv')
  await waitFor(() => expect(within(fileList('Unprobed files')).queryByText('Season 1/s01e03.mkv')).toBeNull())
  expect(within(fileList('Unprobed files')).getAllByRole('listitem')).toHaveLength(2)
})

test('retrying a failed probe queues it again, and a refetch replaces the stacked pages', async () => {
  let retried = false
  let release: (() => void) | undefined
  const gate = new Promise<void>((resolve) => { release = resolve })
  const failedFiles = () => [
    file('x1', 'Extras/behind the scenes.mkv', { state: 'failed', error: 'no codec could be found', task_id: 't1' }),
    file('x2', 'Extras/commentary.mkv', { state: 'failed', error: 'timed out', task_id: 't2' }),
  ]
  stubFiles(
    oneLibraryStubs('a'),
    (id, q) => {
      if (id !== 'a') return notFound()
      if (q.state === 'failed') return json({
        items: retried ? failedFiles().slice(1) : failedFiles(),
        total: retried ? 1 : 2,
      })
      return q.after
        ? json({ items: [file('f3', 'Season 1/s01e03.mkv')], total: 3 })
        : json({ items: [file('f1', 'Season 1/s01e01.mkv'), file('f2', 'Season 1/s01e02.mkv')], total: 3, next_after: 'Season 1/s01e02.mkv' })
    },
    {
      'POST /api/v1/tasks/t1/retry': async () => {
        await gate
        retried = true
        return json({
          id: 't1', job_id: 'j', kind: 'probe', key: 'x1', label: 'Extras/behind the scenes.mkv',
          state: 'pending', priority: 'requested', aged: false, attempts: 1, max_attempts: 3,
          run_after: hoursAgo(0), created_at: hoursAgo(2),
        })
      },
    },
  )
  renderLibraries()
  await screen.findByText('Extras/behind the scenes.mkv')
  expect(within(fileList('Failed files')).getAllByRole('listitem')).toHaveLength(2)

  // Stack one unprobed page onto the first before touching the failed files.
  fireEvent.click(within(activity()).getByRole('button', { name: 'Show more unprobed files' }))
  await screen.findByText('Season 1/s01e03.mkv')

  // Retrying the first failed file: one pending mutation turns every retry button off.
  const row = () => within(fileList('Failed files')).getByText('Extras/behind the scenes.mkv').closest('li')!
  fireEvent.click(within(row()).getByRole('button', { name: 'Retry probe' }))
  await waitFor(() => {
    for (const button of within(fileList('Failed files')).getAllByRole('button', { name: 'Retry probe' })) {
      expect(button).toBeDisabled()
    }
  })

  await act(async () => { release?.() })
  expect(await screen.findByText('Task queued again.')).toBeInTheDocument()

  // The retried file left the failed list on the refetch; the fresh first page also dropped the
  // page the button had stacked on, because it no longer fits what the server said.
  await waitFor(() => expect(within(fileList('Failed files')).getAllByRole('listitem')).toHaveLength(1))
  expect(within(fileList('Failed files')).getByText('Extras/commentary.mkv')).toBeInTheDocument()
  expect(within(fileList('Failed files')).queryByText('Extras/behind the scenes.mkv')).toBeNull()
  const remaining = within(fileList('Failed files')).getByText('Extras/commentary.mkv').closest('li')!
  expect(within(remaining).getByRole('button', { name: 'Retry probe' })).toBeEnabled()

  await waitFor(() => expect(within(fileList('Unprobed files')).queryByText('Season 1/s01e03.mkv')).toBeNull())
  expect(within(fileList('Unprobed files')).getAllByRole('listitem')).toHaveLength(2)
  expect(within(activity()).getByRole('button', { name: 'Show more unprobed files' })).toBeInTheDocument()
})

