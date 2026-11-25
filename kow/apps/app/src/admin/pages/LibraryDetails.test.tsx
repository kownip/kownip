import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ToastProvider } from '@kow/shared'
import type { Library, LibraryCounts } from '../api/client'
import { LibraryDetails, type LibraryDetailsProps } from './LibraryDetails'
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

function setup(props: Partial<LibraryDetailsProps> = {}) {
  vi.stubGlobal('fetch', vi.fn(async () =>
    new Response(JSON.stringify({ schedule: '6h', kind: 'interval', time_zone: 'UTC', next_runs: [] }), { headers: { 'Content-Type': 'application/json' } }),
  ))
  const handlers = { onOpen: vi.fn(), onScan: vi.fn(), onRefreshMetadata: vi.fn(), onEdit: vi.fn() }
  const view = render(
    <QueryClientProvider client={new QueryClient()}>
      <ToastProvider>
        <LibraryDetails row={row} counts={counts} jobs={[]} now={new Date('2026-11-24T12:00:00Z')} {...handlers} {...props} />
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

test('the sheet layout leads with the status and four action tiles, then the counts and two lists', () => {
  const { details, onScan, onRefreshMetadata, onOpen, onEdit } = setup({ sheet: true })
  expect(details.getByText('Healthy')).toBeInTheDocument()
  expect(details.getAllByRole('button').slice(0, 4).map((b) => b.querySelector('b')?.textContent)).toEqual([
    'Scan library', 'Refresh metadata', 'Open library', 'Edit library',
  ])
  expect(details.getByText(/^Last: /)).toBeInTheDocument()
  for (const [name, handler] of [['Scan library', onScan], ['Refresh metadata', onRefreshMetadata], ['Open library', onOpen], ['Edit library', onEdit]] as const) {
    fireEvent.click(details.getByRole('button', { name: new RegExp(`^${name}`) }))
    expect(handler).toHaveBeenCalledWith('a')
  }
  for (const text of ['Series', 'Seasons', 'Episodes', '53', '4.5 GB', 'unmatched', 'not probed']) {
    expect(details.getAllByText(new RegExp(text)).length).toBeGreaterThan(0)
  }
  expect(details.getByRole('heading', { name: 'Schedule' })).toBeInTheDocument()
  expect(details.getByRole('heading', { name: 'Library' })).toBeInTheDocument()
  expect(details.getByRole('switch', { name: 'Automatically look up metadata' })).toBeChecked()
  expect(details.getByText('Folder').parentElement).toHaveTextContent('/media/anime/shows')
})

test('the sheet keeps three big counts for a movies library and shows the rest as a line', () => {
  const movies = { ...lib, kind: 'movies' } as Library
  const { details } = setup({ sheet: true, row: { ...row, lib: movies }, counts: { ...counts, movies: 120, files: 130 } as LibraryCounts })
  expect(details.getAllByText('Movies').length).toBeGreaterThan(0)
  expect(details.getByText('120')).toBeInTheDocument()
  expect(details.queryByText('Series')).toBeNull()
})
