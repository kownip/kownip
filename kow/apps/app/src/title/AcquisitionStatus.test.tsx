// The title page's download and request status: the lane on a row, the selected row's progress button and actions, the
// season chips' counts, the Download overview strip, the refresh after an import, and the phone's episode sheet.
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { PlayContext } from '../player/context'
import { SessionContext, type LoungeSession } from '../lounge/session'
import { LoungeContext } from '../lounge/useLounge'
import { TitleDetail } from './TitleDetail'
import { type LoadedTitle, loadSeriesEpisodes } from '../queries/titleCalls'
import { acquisitionTiming, resetImports, type TitleAcquisition } from './acquisition'
import { acquisitionClient } from '../testAcquisition'

vi.mock('../queries/titleCalls', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../queries/titleCalls')>()),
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
  size: 1_400_000_000, quality: 'webdl-1080p', quality_name: 'WEBDL-1080p', created_at: '2026-11-27T11:50:00Z', message: null, live, client_error: null, can_pause: true, researching: false, ...over,
})
const request = (over: object = {}) => ({ id: 'r1', state: 'grabbed', user_id: 'u1', requested_by: 'Ada', mine: true, created_at: '2026-11-27T11:00:00Z', searched_at: null,
  searching: false, reason: null, next_search_at: null, job_id: null, episodes_total: null, episodes_covered: null, ...over })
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
    if (path === '/api/v1/titles/s1/acquisition' || path === '/api/v1/titles/m1/acquisition') return json(200, { items })
    if (method !== 'GET') return json(204)
    return json(404, { error: { code: 'not_found', message: 'no' } })
  }))
  return { calls, actions: () => calls.filter((c) => c.method !== 'GET'), set: (next: TitleAcquisition[]) => { items = next } }
}

function mount(title: LoadedTitle = series) {
  const session: LoungeSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(
    <QueryClientProvider client={acquisitionClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter>
          <ToastProvider>
            <SessionContext.Provider value={session}>
              <PlayContext.Provider value={vi.fn()}>
                <LoungeContext.Provider value={null}><TitleDetail title={title} startCollapsed={false} /></LoungeContext.Provider>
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
  // A download does not make the row look ready: it stays missing (dimmed).
  expect(row('1-2')).toHaveClass('is-missing')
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
  expect(card).toHaveTextContent('WEBDL-1080p')
  expect(card).toHaveTextContent('Automatic search')
  expect(within(sel).getByRole('link', { name: 'Open in Downloads' })).toHaveAttribute('href', '/admin/download?grab=g1')
  fireEvent.click(within(sel).getByRole('button', { name: 'Pause download' }))
  await waitFor(() => expect(moss.actions()).toEqual([{ method: 'POST', url: '/api/v1/admin/grabs/g1/pause' }]))
})

test('the card shows moss\'s quality name, and the key when moss sends no name', async () => {
  server(true, [{ season: 1, episodes: [2], request: null, grab: grab({ quality: 'odd-key', quality_name: null }) as never }])
  mount()
  const card = (await selectRow('1-2')).querySelector('.acq-card')!
  expect(card).toHaveTextContent('odd-key')
  expect(card).not.toHaveTextContent('WEBDL-1080p')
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
  localStorage.setItem('kownip.title.overview.u1', 'on')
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
  // Off: the chips carry no counts, bars or checks.
  const chip = await screen.findByRole('button', { name: 'Season 1' })
  expect(chip).not.toHaveTextContent('1/3')
  expect(chip.querySelector('.acq-chipbar')).not.toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Season 2' }).querySelector('.acq-count')).not.toBeInTheDocument()
  expect(screen.queryByRole('region', { name: 'Download overview' })).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'More actions' }))
  const entry = screen.getByRole('menuitemcheckbox', { name: 'Download overview' })
  expect(entry).toHaveAttribute('aria-checked', 'false')
  fireEvent.click(entry)
  const strip = await screen.findByRole('region', { name: 'Download overview' })
  expect(screen.getByRole('button', { name: 'Season 1, 1 of 3' })).toHaveTextContent('1/3')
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
  await screen.findByRole('button', { name: 'Season 1' })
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
  expect(item).toHaveClass('is-missing')
  expect(item).not.toHaveClass('is-coming')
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

/** One item for episode 2 of season 1 with this grab or request. */
const at = (over: Partial<TitleAcquisition>): TitleAcquisition[] => [{ season: 1, episodes: [2], request: null, grab: null, ...over } as TitleAcquisition]
const lane = async () => {
  await waitFor(() => expect(row('1-2').querySelector('.acq-lane')).toBeInTheDocument())
  return row('1-2').querySelector<HTMLElement>('.acq-lane')!
}

test('a checking release shows Verifying, the step, the percent and a filled bar', async () => {
  server(true, at({ grab: grab({ live: { ...live, status: 'checking', step: 'Reading PAR2', step_percent: 40, eta_seconds: 120 } }) as never }))
  mount()
  const l = await lane()
  expect(l).toHaveTextContent('Verifying')
  expect(l).toHaveTextContent('Reading PAR2 · 40% · 2 min left')
  const bar = l.querySelector<HTMLElement>('.acq-bar')!
  expect(bar).toHaveAttribute('data-bar', 'progress')
  expect(bar.firstElementChild).toHaveStyle({ width: '40%' })
})

test('an importing grab shows Importing with a hatched bar', async () => {
  server(true, at({ grab: grab({ state: 'importing', live: null }) as never }))
  mount()
  const l = await lane()
  expect(l).toHaveTextContent('Importing')
  expect(l).toHaveTextContent('Adding the file to your library')
  expect(l.querySelector('.acq-bar')).toHaveAttribute('data-bar', 'indeterminate')
})

test('an imported grab shows Adding to library until the item goes', async () => {
  server(true, at({ request: request({ state: 'available' }) as never, grab: grab({ state: 'imported', live: null, imported_at: '2026-11-27T11:59:00Z' }) as never }))
  mount()
  const l = await lane()
  expect(l).toHaveTextContent('Adding to library')
  expect(l).toHaveTextContent('Reading the file…')
  expect(l.querySelector('.acq-bar')).toHaveAttribute('data-bar', 'indeterminate')
})

test('a wanted request between searches shows Not found yet, the reason and the next try; an administrator gets Search now', async () => {
  const next = new Date(Date.now() + 5 * 3600_000).toISOString()
  const moss = server(true, at({ request: request({ state: 'wanted', searching: false, reason: 'no releases were found', next_search_at: next }) as never }))
  mount()
  const l = await lane()
  expect(l).toHaveTextContent('Not found yet')
  expect(l).toHaveTextContent('No releases were found · Tries again in 5 h')
  expect(l.querySelector('.acq-bar')).toHaveAttribute('data-bar', 'none')
  const r = await selectRow('1-2')
  expect(r.querySelector('.acq-card')).toHaveTextContent('No releases were found')
  fireEvent.click(within(r).getByRole('button', { name: 'Search now' }))
  await waitFor(() => expect(moss.actions()).toEqual([{ method: 'POST', url: '/api/v1/admin/requests/r1/search' }]))
})

test('a season request that is partly here: the lane counts the episodes; an administrator gets View job, a viewer does not', async () => {
  const next = new Date(Date.now() + 10 * 60_000 + 20_000).toISOString()
  const partial = request({
    state: 'wanted', reason: 'No release found yet for 4 of 12 episodes (E2–E5)', next_search_at: next, job_id: 'j7', episodes_total: 12, episodes_covered: 8,
  })
  server(true, at({ episodes: [], request: partial as never }))
  mount()
  const l = await lane()
  expect(l).toHaveTextContent('Not found yet')
  expect(l).toHaveTextContent('8 of 12 episodes · No release found yet for 4 of 12 episodes (E2–E5) · Tries again in 10 min')
  const r = await selectRow('1-2')
  expect(r.querySelector('.acq-card')).toHaveTextContent('8 of 12 episodes')
  expect(within(r).getByRole('link', { name: 'View job' })).toHaveAttribute('href', '/admin/jobs/j7')
  cleanup()
  server(false, at({ episodes: [], request: partial as never }))
  mount()
  const viewer = await selectRow('1-2')
  expect(within(viewer).queryByRole('link', { name: 'View job' })).not.toBeInTheDocument()
})

test('a wait for the Usenet provider: Verifying, the step and the next try, with a hatched bar', async () => {
  const waiting = grab({ live: { status: 'checking', total_bytes: 1_400_000_000, remaining_bytes: 0, eta_seconds: 120, message: null, seeding: false, step: 'Waiting for the Usenet provider', step_percent: 0 } })
  server(false, at({ grab: waiting as never }))
  mount()
  const l = await lane()
  expect(l).toHaveTextContent('Verifying')
  expect(l).toHaveTextContent('Waiting for the Usenet provider · retrying in 2 min')
  expect(l).not.toHaveTextContent('%')
  expect(l.querySelector('.acq-bar')).toHaveAttribute('data-bar', 'indeterminate')
})

test('a search that runs now shows Searching, not Search now', async () => {
  server(true, at({ request: request({ state: 'wanted', searching: true }) as never }))
  mount()
  const l = await lane()
  expect(l).toHaveTextContent('Searching')
  expect(l).toHaveTextContent('Searching indexers…')
  const r = await selectRow('1-2')
  expect(within(r).queryByRole('button', { name: 'Search now' })).not.toBeInTheDocument()
})

test('a failed grab moss searches again for shows Searching with the failure, and nothing to press', async () => {
  server(true, at({ grab: grab({ state: 'failed', live: null, can_pause: false, researching: true, message: 'Missing articles' }) as never }))
  mount()
  const l = await lane()
  expect(l).toHaveTextContent('Searching')
  expect(l).toHaveTextContent('The last release failed · looking for another')
  const r = await selectRow('1-2')
  expect(r).toHaveTextContent('Missing articles')
  for (const name of ['Try another release', 'Cancel', 'Stop', 'Search now']) expect(within(r).queryByRole('button', { name })).not.toBeInTheDocument()
})

test('when the search after a failed grab ends, the row does not say Added just now', async () => {
  acquisitionTiming.pollMs = 20
  const moss = server(true, at({ grab: grab({ state: 'failed', live: null, researching: true }) as never }))
  mount()
  await waitFor(() => expect(row('1-2')).toHaveClass('has-acq'))
  moss.set([])
  await waitFor(() => expect(row('1-2')).not.toHaveClass('has-acq'))
  expect(document.body).not.toHaveTextContent('Added just now')
})

const film = { kind: 'movie', movie: { id: 'm1', library_id: 'l1', title: 'Dune', year: 2021, genres: [], runtime_s: 7000, files: [], spoken_languages: [], production_companies: [], production_countries: [], keywords: [], ratings: [] } } as unknown as LoadedTitle
const filmItem = (over: Partial<TitleAcquisition>): TitleAcquisition[] => [{ season: null, episodes: [], request: null, grab: null, ...over } as TitleAcquisition]

test('film: the download shows in the place of Play, with its card under the hero', async () => {
  server(false, filmItem({ request: request() as never, grab: grab({ release_title: 'Dune.2021.1080p' }) as never }))
  mount(film)
  const bar = await screen.findByRole('progressbar', { name: 'Downloading 42%' })
  expect(bar).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: /^Play/ })).not.toBeInTheDocument()
  const card = screen.getByRole('region', { name: 'Download status' })
  expect(card).toHaveTextContent('Dune.2021.1080p')
  expect(card).toHaveTextContent('Downloading 42%')
})

test('film: a request waiting for approval says so, and its requester can cancel it', async () => {
  const moss = server(false, filmItem({ request: request({ state: 'pending' }) as never }))
  mount(film)
  await screen.findByRole('region', { name: 'Download status' })
  expect(screen.getAllByText('Waiting for approval').length).toBeGreaterThan(0)
  fireEvent.click(screen.getByRole('button', { name: 'Cancel request' }))
  await waitFor(() => expect(moss.actions()).toEqual([{ method: 'DELETE', url: '/api/v1/requests/r1' }]))
})

test('phone film: the status replaces the Play row', async () => {
  phoneWidth()
  server(false, filmItem({ grab: grab({ state: 'importing', live: null }) as never }))
  mount(film)
  const main = await waitFor(() => {
    const el = document.querySelector<HTMLElement>('.acq-sheet-main')
    expect(el).toBeInTheDocument()
    return el!
  })
  expect(main).toHaveTextContent('Importing')
  expect(document.querySelector('.acq-card.is-compact')).toHaveTextContent('Adding the file to your library')
})
