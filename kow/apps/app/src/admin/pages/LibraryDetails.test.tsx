import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ToastProvider } from '@kow/shared'
import type { LibraryCounts } from '../api/queries/jobs'
import type { Library } from '../api/queries/libraries'
import { LibraryDetails, LibrarySheet, type LibraryDetailsProps } from './LibraryDetails'
import type { LibraryRow } from './librariesModel'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const lib = {
  id: 'a', name: 'Anime', kind: 'shows', storage_type: 'local', root_path: '/media/anime/shows',
  scan_interval_s: 21600, created_at: '2026-01-01T00:00:00Z', last_scan_at: '2026-11-20T10:00:00Z', auto_metadata: true,
} as Library
const row = { lib, kind: 'healthy', running: undefined, scan: undefined } as LibraryRow
const counts = { library_id: 'a', series: 2, seasons: 6, episodes: 53, files: 53, size_bytes: 4831838208, unmatched: 0, unprobed: 0 } as LibraryCounts

function setup(props: Partial<LibraryDetailsProps> & { sheet?: boolean } = {}) {
  const { sheet, ...rest } = props
  vi.stubGlobal('fetch', vi.fn(async () =>
    new Response(JSON.stringify({ schedule: '6h', kind: 'interval', time_zone: 'UTC', next_runs: [] }), { headers: { 'Content-Type': 'application/json' } }),
  ))
  const handlers = { onOpen: vi.fn(), onScan: vi.fn(), onRefreshMetadata: vi.fn(), onEdit: vi.fn(), onClose: vi.fn() }
  const base = { row, counts, jobs: [], now: new Date('2026-11-24T12:00:00Z'), ...handlers, ...rest }
  const view = render(
    <QueryClientProvider client={new QueryClient()}>
      <ToastProvider>
        {sheet ? <LibrarySheet {...base} /> : <LibraryDetails {...base} />}
      </ToastProvider>
    </QueryClientProvider>,
  )
  return { ...handlers, details: within(view.getByRole('group', { name: 'Anime details' })) }
}

test('the inline layout groups the counts, the details with the schedule, and the four actions', () => {
  const { details, onScan, onRefreshMetadata, onOpen, onEdit } = setup()
  expect(details.getByRole('heading', { name: 'In this library' })).toBeInTheDocument()
  expect(details.getByRole('heading', { name: 'Library details' })).toBeInTheDocument()
  expect(details.getByText('/media/anime/shows')).toBeInTheDocument()
  expect(details.getByRole('switch', { name: 'Automatically look up metadata' })).toBeChecked()
  for (const [name, handler] of [['Scan library', onScan], ['Refresh metadata', onRefreshMetadata], ['Open library', onOpen], ['Edit library', onEdit]] as const) {
    fireEvent.click(details.getByRole('button', { name }))
    expect(handler).toHaveBeenCalledWith('a')
  }
})

test('the sheet opens on Overview with the status, counts and Open, and pins Scan and Refresh', () => {
  const { details, onScan, onRefreshMetadata, onOpen, onEdit } = setup({ sheet: true })
  expect(details.getByText('Healthy')).toBeInTheDocument()
  const tabs = within(screen.getByRole('tablist', { name: 'Anime details' })).getAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toEqual(['Overview', 'Schedule', 'Details'])
  expect(tabs[0]).toHaveAttribute('aria-selected', 'true')
  expect(details.getByRole('tabpanel', { name: 'Overview' })).toBeInTheDocument()
  for (const text of ['Series', 'Seasons', 'Episodes', '53', '4.5 GB', 'unmatched', 'not probed']) {
    expect(details.getAllByText(new RegExp(text)).length).toBeGreaterThan(0)
  }
  expect(details.queryByRole('switch')).toBeNull()
  fireEvent.click(details.getByRole('button', { name: /^Open library/ }))
  expect(onOpen).toHaveBeenCalledWith('a')
  // The pinned bar and the header's pencil sit outside the tab panel, so they work on every tab.
  const bar = screen.getByRole('contentinfo')
  fireEvent.click(within(bar).getByRole('button', { name: 'Scan library' }))
  fireEvent.click(within(bar).getByRole('button', { name: 'Refresh metadata' }))
  fireEvent.click(screen.getByRole('button', { name: 'Edit library' }))
  expect(onScan).toHaveBeenCalledWith('a')
  expect(onRefreshMetadata).toHaveBeenCalledWith('a')
  expect(onEdit).toHaveBeenCalledWith('a')
})

test('the Schedule and Details tabs show the schedule controls and the library facts', () => {
  const { details } = setup({ sheet: true })
  fireEvent.click(screen.getByRole('tab', { name: 'Schedule' }))
  expect(details.getByRole('tabpanel', { name: 'Schedule' })).toBeInTheDocument()
  expect(details.getByRole('switch', { name: 'Automatically look up metadata' })).toBeChecked()
  expect(details.getByText('Last scan')).toBeInTheDocument()
  fireEvent.click(screen.getByRole('tab', { name: 'Details' }))
  expect(details.queryByRole('switch')).toBeNull()
  expect(details.getByText('Folder').parentElement).toHaveTextContent('/media/anime/shows')
  expect(details.getByText('Storage').parentElement).toHaveTextContent('local')
})

test('the sheet keeps three big counts for a movies library and shows the rest as a line', () => {
  const movies = { ...lib, kind: 'movies' } as Library
  const { details } = setup({ sheet: true, row: { ...row, lib: movies }, counts: { ...counts, movies: 120, files: 130 } as LibraryCounts })
  expect(details.getAllByText('Movies').length).toBeGreaterThan(0)
  expect(details.getByText('120')).toBeInTheDocument()
  expect(details.queryByText('Series')).toBeNull()
})
