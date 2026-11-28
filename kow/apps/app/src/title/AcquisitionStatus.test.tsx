// The title page's download and request status: the lane on a row, the selected row's progress button and actions, the
// season chips' counts, the Download overview strip, the refresh after an import, and the phone's episode sheet.
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { PlayContext } from '../player/context'
import { SessionContext, type LoungeSession } from '../lounge/session'
import { LoungeContext } from '../lounge/useLounge'
import { TitleDetail, type LoadedTitle } from './TitleDetail'
import { acquisitionTiming, resetImports, type TitleAcquisition } from './acquisition'
import { loadSeriesEpisodes } from './api'

vi.mock('./api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./api')>()),
  loadSeriesEpisodes: vi.fn(),
  loadSeriesProgress: vi.fn(async () => ({ items: [] })),
  loadContinue: vi.fn(async () => ({ items: [] })),
  loadLibrary: vi.fn(async () => ({ id: 'l1', name: 'Shows' })),
  loadMore: vi.fn(async () => []),
  loadEpisode: vi.fn(async () => { throw new Error('not found') }),
}))

const series = { kind: 'series', series: { id: 's1', library_id: 'l1', title: 'Ashfall', year: 2024, external_ids: { tvdb: '81189' }, genres: [], seasons: [{ id: 'se1', number: 1 }, { id: 'se2', number: 2 }], ratings: [] } } as unknown as LoadedTitle

// Season 1: episode 1 is held, 2 and 3 are not, 4 has not aired. Season 2: its one episode is held.
const owned = (id: string, season: number, number: number) => ({ id, series_id: 's1', season_number: season, number, title: `Ep ${number}`, availability: 'available', playable: true, files: [] })
const guide = {
  seasons: [{ number: 1, title: 'Season 1' }, { number: 2, title: 'Season 2' }],
  items: [
    owned('e1', 1, 1),
    { id: 'e2', series_id: 's1', season_number: 1, number: 2, title: 'Second', availability: 'missing' },
    { id: 'e3', series_id: 's1', season_number: 1, number: 3, title: 'Third', availability: 'missing' },
    { id: 'e4', series_id: 's1', season_number: 1, number: 4, title: 'Fourth', availability: 'unaired' },
    owned('e21', 2, 1),
  ],
}
const guideImported = { ...guide, items: guide.items.map((e) => (e.id === 'e2' ? owned('e2', 1, 2) : e)) }

const live = { status: 'downloading', total_bytes: 1_400_000_000, remaining_bytes: 810_000_000, eta_seconds: 240, message: null, seeding: false }
const grab = (over: object = {}) => ({
  id: 'g1', state: 'downloading', release_title: 'Ashfall.S01E02.1080p.WEB', indexer_name: 'NZBgeek', client_name: 'SABnzbd', protocol: 'usenet',
  size: 1_400_000_000, quality: 'WEBDL-1080p', created_at: '2026-11-27T11:50:00Z', message: null, live, client_error: null, can_pause: true, ...over,
})
const request = (over: object = {}) => ({ id: 'r1', state: 'grabbed', user_id: 'u1', requested_by: 'Ada', mine: true, created_at: '2026-11-27T11:00:00Z', searched_at: null, ...over })
const downloading: TitleAcquisition[] = [{ season: 1, episodes: [2], request: null, grab: grab() as never }]

type Call = { method: string; url: string }
const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })

/** A fake moss: the signed-in user, the acquisition list (`set` changes it) and 204 for actions. */
function server(is_admin: boolean, list: TitleAcquisition[]) {
  const calls: Call[] = []
  let items = list
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? 'GET'
    const path = String(url).split('?')[0]!
    calls.push({ method, url: String(url) })
    if (path.endsWith('/auth/me')) return json(200, { id: 'u1', username: 'ada', display_name: 'Ada', is_admin })
    if (path === '/api/v1/titles/s1/acquisition') return json(200, { items })
    if (method !== 'GET') return json(204)
    return json(404, { error: { code: 'not_found', message: 'no' } })
  }))
  return { calls, actions: () => calls.filter((c) => c.method !== 'GET'), set: (next: TitleAcquisition[]) => { items = next } }
}

function mount() {
  const session: LoungeSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter>
          <ToastProvider>
            <SessionContext.Provider value={session}>
              <PlayContext.Provider value={vi.fn()}>
                <LoungeContext.Provider value={null}><TitleDetail title={series} startCollapsed={false} /></LoungeContext.Provider>
              </PlayContext.Provider>
            </SessionContext.Provider>
          </ToastProvider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

const row = (key: string) => document.querySelector<HTMLElement>(`.td-ep[data-ep="${key}"]`)!
/** Waits for the row's lane, then selects the row. */
async function selectRow(key: string) {
  await waitFor(() => expect(row(key).querySelector('.acq-lane')).toBeInTheDocument())
  fireEvent.click(row(key).querySelector('.td-pick')!)
  await waitFor(() => expect(row(key)).toHaveClass('is-sel'))
  return row(key)
}
const phoneWidth = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))

beforeEach(() => {
  vi.stubGlobal('scrollTo', vi.fn())
  localStorage.clear()
  localStorage.setItem('kow.tip.slash', '1')
  vi.mocked(loadSeriesEpisodes).mockReset()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  resetImports()
  acquisitionTiming.pollMs = 5000
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('a missing episode that downloads shows the status lane; the other rows do not change', async () => {
  server(true, downloading)
  mount()
  await waitFor(() => expect(row('1-2')).toHaveClass('has-acq'))
  const lane = row('1-2').querySelector('.acq-lane')!
  expect(lane).toHaveTextContent('Downloading 42%')
  expect(lane).toHaveTextContent('4 min left')
  expect(lane).toHaveTextContent('590 MB of 1.4 GB')
  expect(row('1-3')).not.toHaveClass('has-acq')
  expect(row('e1')).not.toHaveClass('has-acq')
})

test('an administrator pauses from the selected row; the card shows the release and the facts', async () => {
  const moss = server(true, downloading)
  mount()
  const sel = await selectRow('1-2')
  // The lane gives way to the length on the selected row.
  expect(sel.querySelector('.acq-lane')).not.toBeInTheDocument()
  const card = sel.querySelector('.acq-card')!
  expect(card).toHaveAttribute('data-material', 'well')
  expect(card).toHaveTextContent('Ashfall.S01E02.1080p.WEB')
  expect(card).toHaveTextContent('NZBgeek · SABnzbd')
  expect(card).toHaveTextContent('590 MB of 1.4 GB')
  expect(card).toHaveTextContent('Automatic search')
  expect(within(sel).getByRole('link', { name: 'Open in Downloads' })).toHaveAttribute('href', '/admin/download')
  fireEvent.click(within(sel).getByRole('button', { name: 'Pause download' }))
  await waitFor(() => expect(moss.actions()).toEqual([{ method: 'POST', url: '/api/v1/admin/grabs/g1/pause' }]))
})

test('a paused download offers Resume to an administrator', async () => {
  const moss = server(true, [{ season: 1, episodes: [2], request: null, grab: grab({ live: { ...live, status: 'paused' } }) as never }])
  mount()
  const sel = await selectRow('1-2')
  const resume = within(sel).getByRole('button', { name: 'Resume download' })
  expect(resume).toHaveTextContent('Paused · 42%')
  fireEvent.click(resume)
  await waitFor(() => expect(moss.actions()).toEqual([{ method: 'POST', url: '/api/v1/admin/grabs/g1/resume' }]))
})

test('Try another release removes the grab with blocklist=true', async () => {
  const moss = server(true, downloading)
  mount()
  const sel = await selectRow('1-2')
  fireEvent.click(within(sel).getByRole('button', { name: 'Try another release' }))
  await waitFor(() => expect(moss.actions()).toEqual([{ method: 'DELETE', url: '/api/v1/admin/grabs/g1?blocklist=true' }]))
})

const importFailed: TitleAcquisition[] = [{ season: 1, episodes: [2], request: null, grab: grab({ state: 'import_failed', message: 'No episode matches', live: { ...live, status: 'completed' } }) as never }]

test('a failed import shows the reason, with Retry import and Pick another release for an administrator', async () => {
  const moss = server(true, importFailed)
  mount()
  const sel = await selectRow('1-2')
  expect(within(sel).getByRole('progressbar', { name: 'Import failed' })).toBeInTheDocument()
  expect(sel.querySelector('.acq-card-note')).toHaveTextContent('No episode matches')
  fireEvent.click(within(sel).getByRole('button', { name: 'Retry import' }))
  await waitFor(() => expect(moss.actions()).toEqual([{ method: 'POST', url: '/api/v1/admin/grabs/g1/import' }]))
  fireEvent.click(within(sel).getByRole('button', { name: 'Pick another release' }))
  await waitFor(() => expect(moss.actions()).toContainEqual({ method: 'DELETE', url: '/api/v1/admin/grabs/g1?blocklist=true' }))
})

test('a person who is not an administrator sees the failed import and the reason, with no actions', async () => {
  server(false, importFailed)
  mount()
  const sel = await selectRow('1-2')
  expect(within(sel).getByRole('progressbar', { name: 'Import failed' })).toBeInTheDocument()
  expect(sel.querySelector('.acq-card-note')).toHaveTextContent('No episode matches')
  expect(within(sel).queryByRole('button', { name: 'Retry import' })).not.toBeInTheDocument()
  expect(within(sel).queryByRole('button', { name: 'Pick another release' })).not.toBeInTheDocument()
})

test('Try another release does not count the removed grab as an import', async () => {
  acquisitionTiming.pollMs = 20
  const moss = server(true, downloading)
  mount()
  const sel = await selectRow('1-2')
  fireEvent.click(within(sel).getByRole('button', { name: 'Try another release' }))
  await waitFor(() => expect(moss.actions()).toHaveLength(1))
  moss.set([])
  await waitFor(() => expect(row('1-2')).not.toHaveClass('has-acq'))
  expect(document.body).not.toHaveTextContent('Added just now')
})

test('Cancel download asks first, then removes the grab and the request', async () => {
  const moss = server(true, [{ season: 1, episodes: [2], request: request() as never, grab: grab() as never }])
  mount()
  const sel = await selectRow('1-2')
  fireEvent.click(within(sel).getByRole('button', { name: 'Cancel download' }))
  const ask = await screen.findByRole('alertdialog', { name: 'Cancel this download?' })
  fireEvent.click(within(ask).getByRole('button', { name: 'Cancel download' }))
  await waitFor(() => expect(moss.actions()).toEqual([
    { method: 'DELETE', url: '/api/v1/admin/grabs/g1' },
    { method: 'DELETE', url: '/api/v1/requests/r1' },
  ]))
})

test('a requester sees the progress, not a button, and only Cancel request for their own request', async () => {
  server(false, [{ season: 1, episodes: [2], request: request() as never, grab: grab() as never }])
  mount()
  const sel = await selectRow('1-2')
  expect(within(sel).queryByRole('button', { name: 'Pause download' })).not.toBeInTheDocument()
  const bar = within(sel).getByRole('progressbar', { name: 'Downloading 42%' })
  expect(bar).toHaveAttribute('aria-valuenow', '42')
  const buttons = within(sel.querySelector('.td-grp')!).getAllByRole('button').map((b) => b.getAttribute('aria-label'))
  expect(buttons).toEqual(['Cancel request', expect.stringMatching(/^Details/)])
  expect(within(sel).queryByRole('link', { name: 'Open in Downloads' })).not.toBeInTheDocument()
  expect(sel.querySelector('.acq-card')).toHaveTextContent('by you')
})

test('season chips count the held episodes (not the unaired one) and check a complete season', async () => {
  server(true, downloading)
  mount()
  const one = await screen.findByRole('button', { name: 'Season 1, 1 of 3' })
  expect(one).toHaveAttribute('aria-pressed', 'true')
  expect(one).toHaveTextContent('1/3')
  expect(one.querySelector('.acq-chipbar')).toBeInTheDocument()
  const two = screen.getByRole('button', { name: 'Season 2, 1 of 1' })
  expect(two.querySelector('.acq-count.is-done svg')).toBeInTheDocument()
  expect(two.querySelector('.acq-chipbar')).not.toBeInTheDocument()
})

test('Download overview: More turns the strip on, the setting is kept per user, and × hides it', async () => {
  server(true, downloading)
  mount()
  await screen.findByRole('button', { name: 'Season 1, 1 of 3' })
  expect(screen.queryByRole('region', { name: 'Download overview' })).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'More actions' }))
  const entry = screen.getByRole('menuitemcheckbox', { name: 'Download overview' })
  expect(entry).toHaveAttribute('aria-checked', 'false')
  fireEvent.click(entry)
  const strip = await screen.findByRole('region', { name: 'Download overview' })
  expect(strip).toHaveTextContent('Season 1 · 1 of 3 in the library · 1 on the way')
  expect([...strip.querySelectorAll('.acq-seg')].map((s) => s.getAttribute('data-state'))).toEqual(['owned', 'downloading', 'none', 'none'])
  expect(localStorage.getItem('kownip.title.overview.u1')).toBe('on')
  fireEvent.click(within(strip).getByRole('button', { name: 'Hide download overview' }))
  await waitFor(() => expect(screen.queryByRole('region', { name: 'Download overview' })).not.toBeInTheDocument())
  expect(localStorage.getItem('kownip.title.overview.u1')).toBeNull()
})

test('the setting belongs to the user: another user on the device does not see the strip', async () => {
  localStorage.setItem('kownip.title.overview.u2', 'on')
  server(true, downloading)
  mount()
  await screen.findByRole('button', { name: 'Season 1, 1 of 3' })
  expect(screen.queryByRole('region', { name: 'Download overview' })).not.toBeInTheDocument()
})

test('when a grab goes away the episodes are read again, and the imported row says Added just now', async () => {
  acquisitionTiming.pollMs = 20
  const moss = server(true, downloading)
  mount()
  await waitFor(() => expect(row('1-2')).toHaveClass('has-acq'))
  const reads = vi.mocked(loadSeriesEpisodes).mock.calls.length
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guideImported as never)
  moss.set([])
  await waitFor(() => expect(vi.mocked(loadSeriesEpisodes).mock.calls.length).toBeGreaterThan(reads))
  await waitFor(() => expect(row('e2')).toBeInTheDocument())
  expect(row('e2')).not.toHaveClass('has-acq')
  expect(row('e2').querySelector('.td-m')).toHaveTextContent('Added just now')
})

test('phone: the row says how far the download is, and the sheet shows the progress button and the labelled actions', async () => {
  phoneWidth()
  const moss = server(true, downloading)
  mount()
  const item = await waitFor(() => {
    const el = document.querySelector<HTMLElement>('.td-pep[data-ep="1-2"]')
    expect(el?.querySelector('.acq-pstatus')).toBeInTheDocument()
    return el!
  })
  expect(item.querySelector('.acq-pstatus')).toHaveTextContent('Downloading · 42% · 4 min')
  expect(item.querySelector('.acq-pbar')).toBeInTheDocument()
  expect(item.querySelector('.acq-still')).toBeInTheDocument()
  fireEvent.click(within(item).getByRole('button', { name: /Second/ }))
  const sheet = await screen.findByRole('dialog')
  const actions = within(sheet).getByRole('group', { name: 'Download actions' })
  expect(within(actions).getAllByRole('button').map((b) => b.getAttribute('aria-label'))).toEqual(['Try another release', 'Cancel download', 'Open in Downloads', 'More'])
  expect(sheet.querySelector('.acq-card.is-compact')).toBeInTheDocument()
  fireEvent.click(within(sheet).getByRole('button', { name: 'Pause download' }))
  await waitFor(() => expect(moss.actions()).toEqual([{ method: 'POST', url: '/api/v1/admin/grabs/g1/pause' }]))
})
