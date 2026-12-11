// The Monitoring dialog: the preset, the series, season and episode request bodies, Cancel and Escape, and the drawer
// at phone width. Plus the More entry that opens it on the title page.
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { ReactNode } from 'react'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { PlayContext } from '../player/context'
import { SessionContext, type LoungeSession } from '../lounge/session'
import { LoungeContext } from '../lounge/useLounge'
import { EPISODE_BATCH, MovieMonitoringDialog, SeriesMonitoringDialog, monitoringChanges, previewPreset } from './MonitoringDialog'
import { TitleDetail } from './TitleDetail'
import type { LoadedTitle } from '../queries/titleCalls'
import { acquisitionClient } from '../testAcquisition'

vi.mock('../queries/titleCalls', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../queries/titleCalls')>()),
  loadSeriesEpisodes: vi.fn(async () => ({
    seasons: [{ number: 1, title: 'Season 1' }, { number: 2, title: 'Season 2' }, { number: 0, title: 'Specials' }],
    items: [
      { id: 'e1', series_id: 's1', season_number: 1, number: 1, title: 'Pilot', air_date: '2024-01-05', availability: 'available', playable: true, files: [] },
      { id: 'e2', series_id: 's1', season_number: 1, number: 2, title: 'Second', availability: 'missing' },
    ],
  })),
  loadSeriesProgress: vi.fn(async () => ({ items: [] })),
  loadContinue: vi.fn(async () => ({ items: [] })),
  loadLibrary: vi.fn(async () => ({ id: 'l1', name: 'Shows' })),
  loadMore: vi.fn(async () => []),
  loadEpisode: vi.fn(async () => { throw new Error('not found') }),
}))

beforeEach(() => { vi.stubGlobal('scrollTo', vi.fn()) })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const ep = (id: string, season: number, number: number, monitored: boolean) => ({ id, series_id: 's1', season_id: `se${season}`, season, number, monitored })
const FLAGS = {
  id: 's1', monitored: true,
  seasons: [{ id: 'se0', series_id: 's1', number: 0, monitored: false }, { id: 'se1', series_id: 's1', number: 1, monitored: true }, { id: 'se2', series_id: 's1', number: 2, monitored: true }],
  episodes: [ep('x1', 0, 1, false), ep('e1', 1, 1, true), ep('e2', 1, 2, false), ep('e3', 2, 1, true), ep('e4', 2, 2, true)],
}

type Call = { method: string; path: string; body?: unknown }
/** A fake moss: the flags, the film's settings, the preset (answered with `after`) and the writes (which can fail). */
function server({ after = FLAGS, fail = '' }: { after?: typeof FLAGS; fail?: string } = {}) {
  const calls: Call[] = []
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0]!
    const method = init?.method ?? 'GET'
    calls.push({ method, path, body: init?.body ? JSON.parse(String(init.body)) : undefined })
    if (path.endsWith('/auth/me')) return json(200, { id: 'u1', username: 'ada', display_name: 'Ada', is_admin: true })
    if (fail && `${method} ${path}` === fail) return json(500, { error: { code: 'internal', message: 'boom' } })
    if (path === '/api/v1/admin/series/s1/monitoring') return json(200, method === 'POST' ? after : FLAGS)
    if (path === '/api/v1/admin/movies/m1/settings') return json(200, { id: 'm1', library_id: 'l1', monitored: true, profile_id: null, tags: [], path: null, minimum_availability: 'released' })
    if (method !== 'GET') return json(200, {})
    return json(404, { error: { code: 'not_found', message: 'no' } })
  }))
  return { calls, writes: () => calls.filter((c) => c.method !== 'GET' && !c.path.endsWith('/auth/me')), reads: () => calls.filter((c) => c.method === 'GET' && c.path.endsWith('/monitoring')).length }
}

const phoneWidth = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))

function mount(node: ReactNode) {
  render(
    <QueryClientProvider client={acquisitionClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider><MemoryRouter><ToastProvider>{node}</ToastProvider></MemoryRouter></AuthProvider>
    </QueryClientProvider>,
  )
}
const openSeries = async (onClose = vi.fn()) => {
  mount(<SeriesMonitoringDialog series={{ id: 's1', title: 'Ashfall' }} onClose={onClose} />)
  await screen.findByRole('checkbox', { name: 'Monitor Season 1' })
  return onClose
}
const box = (name: string) => screen.getByRole('checkbox', { name }) as HTMLInputElement
const expand = (season: string) => fireEvent.click(screen.getByRole('button', { name: new RegExp(`^${season}`) }))
const pickPreset = async (label: string) => {
  fireEvent.click(screen.getByRole('button', { name: /^Monitor: / }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: label }))
}
const save = () => fireEvent.click(screen.getByRole('button', { name: 'Save' }))

test('the seasons list specials last, with the count of monitored episodes, and opens to the episodes', async () => {
  server()
  await openSeries()
  const names = within(screen.getByRole('list', { name: 'Seasons' })).getAllByRole('button').map((b) => b.textContent)
  expect(names).toEqual(['Season 11/2', 'Season 22/2', 'Specials0/1'])
  expect(screen.queryByRole('checkbox', { name: 'Monitor Season 1 episode 1' })).toBeNull()
  expand('Season 1')
  expect(box('Monitor Season 1 episode 1').checked).toBe(true)
  expect(box('Monitor Season 1 episode 2').checked).toBe(false)
  expect(screen.getByText('Pilot')).toBeTruthy()
  expect(screen.getByText(/Jan 5, 2024/)).toBeTruthy()
})

test('a simple preset shows its result at once; Save posts the preset and re-reads the flags', async () => {
  const after = previewPreset(FLAGS, 'first_season')!
  const moss = server({ after })
  const onClose = await openSeries()
  const reads = moss.reads()
  await pickPreset('First Season')
  expand('Season 2')
  expect(box('Monitor Season 2 episode 1').checked).toBe(false)
  expect(box('Monitor Season 2').checked).toBe(false)
  expect(box('Monitor Specials').checked).toBe(false)
  expect(moss.writes()).toEqual([])
  save()
  await waitFor(() => expect(onClose).toHaveBeenCalled())
  expect(moss.writes()).toEqual([{ method: 'POST', path: '/api/v1/admin/series/s1/monitoring', body: { preset: 'first_season' } }])
  expect(moss.reads()).toBeGreaterThan(reads)
})

test('a preset kownip cannot preview is applied on Save, and a change made after it is sent on top', async () => {
  const moss = server()
  const onClose = await openSeries()
  await pickPreset('Missing Episodes')
  expect(screen.getByText(/applies this preset when you save/)).toBeTruthy()
  fireEvent.click(box('Monitor Season 2'))
  save()
  await waitFor(() => expect(onClose).toHaveBeenCalled())
  expect(moss.writes()).toEqual([
    { method: 'POST', path: '/api/v1/admin/series/s1/monitoring', body: { preset: 'missing' } },
    { method: 'PATCH', path: '/api/v1/admin/seasons/se2', body: { monitored: false } },
  ])
})

test('Save sends only the changed flags: the series, each season, and the episodes grouped by value', async () => {
  const moss = server()
  const onClose = await openSeries()
  fireEvent.click(screen.getByRole('switch', { name: 'Monitored' }))
  fireEvent.click(box('Monitor Season 2'))
  expand('Season 1')
  expand('Season 2')
  fireEvent.click(box('Monitor Season 1 episode 2'))
  fireEvent.click(box('Monitor Season 2 episode 1'))
  fireEvent.click(box('Monitor Season 2 episode 2'))
  // Changed and changed back: not sent.
  fireEvent.click(box('Monitor Season 1 episode 1'))
  fireEvent.click(box('Monitor Season 1 episode 1'))
  save()
  await waitFor(() => expect(onClose).toHaveBeenCalled())
  expect(moss.writes()).toEqual([
    { method: 'PATCH', path: '/api/v1/admin/series/s1/settings', body: { monitored: false } },
    { method: 'PATCH', path: '/api/v1/admin/seasons/se2', body: { monitored: false } },
    { method: 'PUT', path: '/api/v1/admin/episodes/monitored', body: { ids: ['e2'], monitored: true } },
    { method: 'PUT', path: '/api/v1/admin/episodes/monitored', body: { ids: ['e3', 'e4'], monitored: false } },
  ])
})

test('the episode calls hold at most 1000 ids each', () => {
  const many = { ...FLAGS, episodes: Array.from({ length: EPISODE_BATCH + 5 }, (_, i) => ep(`n${i}`, 1, i + 1, false)) }
  const draft = { ...many, episodes: many.episodes.map((e) => ({ ...e, monitored: true })) }
  const calls = monitoringChanges(many, draft, many).episodes
  expect(calls.map((c) => [c.ids.length, c.monitored])).toEqual([[EPISODE_BATCH, true], [5, true]])
})

test('a refused save shows the error and keeps the dialog open with the changes', async () => {
  server({ fail: 'PUT /api/v1/admin/episodes/monitored' })
  const onClose = await openSeries()
  expand('Season 1')
  fireEvent.click(box('Monitor Season 1 episode 2'))
  save()
  expect(await screen.findByText(/Couldn't save the monitoring/)).toBeTruthy()
  expect(onClose).not.toHaveBeenCalled()
  expect(screen.getByRole('dialog', { name: 'Series Monitoring' })).toBeTruthy()
  expect(box('Monitor Season 1 episode 2').checked).toBe(true)
})

test('Cancel and Escape close the dialog and send nothing', async () => {
  const moss = server()
  const onClose = await openSeries()
  fireEvent.click(box('Monitor Season 1'))
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(onClose).toHaveBeenCalledTimes(1)
  fireEvent.keyDown(box('Monitor Season 1'), { key: 'Escape' })
  expect(onClose).toHaveBeenCalledTimes(2)
  expect(moss.writes()).toEqual([])
})

test('the dialog is a centred modal on a wide screen and a bottom drawer at phone width', async () => {
  server()
  await openSeries()
  expect(document.querySelector('.drawer.tdlg')).toHaveClass('drawer-modal')
  cleanup()
  phoneWidth()
  await openSeries()
  const sheet = document.querySelector('.drawer.tdlg')!
  expect(sheet).toHaveClass('drawer-bottom')
  expect(sheet).not.toHaveClass('drawer-modal')
  expect(sheet.querySelector('.drawer-grab')).toBeTruthy()
})

test('a film: one switch, saved through its settings', async () => {
  const moss = server()
  const onClose = vi.fn()
  mount(<MovieMonitoringDialog movie={{ id: 'm1', title: 'Dune' }} onClose={onClose} />)
  const sw = await screen.findByRole('switch', { name: 'Monitored' })
  expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled()
  fireEvent.click(sw)
  save()
  await waitFor(() => expect(onClose).toHaveBeenCalled())
  expect(moss.writes()).toEqual([{ method: 'PATCH', path: '/api/v1/admin/movies/m1/settings', body: { monitored: false } }])
})

test('on the title page Series Monitoring in More opens the dialog; Cancel discards the changes', async () => {
  server()
  const session: LoungeSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  const series = { kind: 'series', series: { id: 's1', library_id: 'l1', title: 'Ashfall', year: 2024, genres: [], seasons: [{ id: 'se1', number: 1 }], ratings: [] } } as unknown as LoadedTitle
  mount(
    <SessionContext.Provider value={session}><PlayContext.Provider value={vi.fn()}>
      <LoungeContext.Provider value={null}><TitleDetail title={series} startCollapsed={false} /></LoungeContext.Provider>
    </PlayContext.Provider></SessionContext.Provider>,
  )
  const open = async () => {
    fireEvent.click(await screen.findByRole('button', { name: 'More actions' }))
    fireEvent.click(await within(await screen.findByRole('menu', { name: 'More actions' })).findByRole('menuitem', { name: 'Series Monitoring' }))
    return screen.findByRole('dialog', { name: 'Series Monitoring' })
  }
  await open()
  fireEvent.click(await screen.findByRole('checkbox', { name: 'Monitor Season 1' }))
  expect(box('Monitor Season 1').checked).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Series Monitoring' })).toBeNull())
  await open()
  expect((await screen.findByRole('checkbox', { name: 'Monitor Season 1' }) as HTMLInputElement).checked).toBe(true)
})
