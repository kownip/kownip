import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { PlayContext, type PlayFn } from '../player/context'
import { SessionContext, type LoungeSession } from '../lounge/session'
import { LoungeContext, type Lounge } from '../lounge/useLounge'
import { expectWire, makeLounge, makeMember, makeRoom } from '../lounge/testing'
import { TitleDetail, episodeMenu, type LoadedTitle } from './TitleDetail'
import { loadEpisode, loadSeriesEpisodes, loadSeriesProgress } from './api'

vi.mock('./api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./api')>()),
  loadSeriesEpisodes: vi.fn(async () => ({
    seasons: [{ number: 1, title: 'Season 1' }],
    items: [
      { id: 'e1', series_id: 's1', season_number: 1, number: 1, title: 'Pilot', availability: 'available', playable: true, files: [] },
      { id: 'e2', series_id: 's1', season_number: 1, number: 2, title: 'Second', availability: 'available', playable: true, files: [] },
    ],
  })),
  loadSeriesProgress: vi.fn(async () => ({ items: [], next_episode_id: 'e1' })),
  loadContinue: vi.fn(async () => ({ items: [] })),
  loadLibrary: vi.fn(async () => ({ id: 'l1', name: 'Films' })),
  loadMore: vi.fn(async () => []),
  loadEpisode: vi.fn(async () => { throw new Error('not found') }),
}))

beforeEach(() => {
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })))
  vi.stubGlobal('scrollTo', vi.fn())
  localStorage.setItem('kow.tip.slash', '1')
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const movie = { kind: 'movie', movie: { id: 'm1', library_id: 'l1', title: 'Dune', year: 2021, genres: [], runtime_s: 7000, files: [{ id: 'f1', playable: true, tracks: [] }], spoken_languages: [], production_companies: [], production_countries: [], keywords: [], ratings: [] } } as unknown as LoadedTitle
const series = { kind: 'series', series: { id: 's1', library_id: 'l1', title: 'Ashfall', year: 2024, genres: [], seasons: [{ id: 'se1', number: 1 }], ratings: [] } } as unknown as LoadedTitle

const sam = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
const inRoom = (room = {}, me = makeMember()) => makeLounge({ room: makeRoom(room), memberId: me.id, members: [me, sam], send: vi.fn(expectWire) })

function mount(title: LoadedTitle, lounge: Lounge | null, play: PlayFn = vi.fn()) {
  const session: LoungeSession = { entered: lounge ? { id: 'r1' } : null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter>
          <ToastProvider>
            <SessionContext.Provider value={session}>
              <PlayContext.Provider value={play}>
                <LoungeContext.Provider value={lounge}><TitleDetail title={title} startCollapsed={false} /></LoungeContext.Provider>
              </PlayContext.Provider>
            </SessionContext.Provider>
          </ToastProvider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test('not in a room: Play, and no Lounge action on the title page', () => {
  const play = vi.fn<PlayFn>()
  mount(movie, null, play)
  expect(screen.queryByRole('button', { name: 'Start a Lounge Room' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /^Play/ }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: 'm1' }))
})

test('the host of a room with no title: the primary button is a plain Play and sends set_item', () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: null, file_id: null, phase: 'idle' })
  mount(movie, l, play)
  expect(screen.queryByRole('button', { name: 'Start a Lounge Room' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /^Play/ }))
  expect(l.send).toHaveBeenCalledWith({ t: 'set_item', item_id: 'm1' })
  expect(play).not.toHaveBeenCalled()
})

test("on the room's title the host's primary button is a plain Play and opens the player", () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: 'm1' })
  mount(movie, l, play)
  fireEvent.click(screen.getByRole('button', { name: /^Play/ }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: 'm1' }))
  expect(l.send).not.toHaveBeenCalled()
})

test('a member who is not the host: normal Play on their own, no Lounge button', () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: 'm9', host: 'u2' })
  mount(movie, l, play)
  expect(screen.queryByRole('button', { name: /^Start a Lounge Room$/ })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /^Play/ }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: 'm1' }))
  expect(l.send).not.toHaveBeenCalled()
})

test('a series: the host sends the hero episode, and an episode row sends its own id', async () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: null, file_id: null, phase: 'idle' })
  mount(series, l, play)
  const main = await screen.findByRole('button', { name: /^Play S1/ })
  fireEvent.click(main)
  expect(l.send).toHaveBeenLastCalledWith({ t: 'set_item', item_id: 'e1' })
  fireEvent.click(await screen.findByRole('button', { name: 'Play Second' }))
  expect(l.send).toHaveBeenLastCalledWith({ t: 'set_item', item_id: 'e2' })
  expect(play).not.toHaveBeenCalled()
})

/* ---- the nine-dot admin actions ---- */

const signedInAs = (is_admin: boolean) => vi.stubGlobal('fetch', vi.fn(async (url: string) => String(url).endsWith('/auth/me')
  ? new Response(JSON.stringify({ id: 'u1', username: 'ada', display_name: 'Ada', is_admin }), { status: 200 })
  : new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })))

test('an administrator gets the nine-dot button right before More actions, for a film and a series', async () => {
  signedInAs(true)
  mount(movie, null)
  const nine = await screen.findByRole('button', { name: 'Title actions' })
  const nextTo = (el: HTMLElement) => el.closest('.ta')?.nextElementSibling as HTMLElement
  expect(nextTo(nine)).toContainElement(screen.getByRole('button', { name: 'More actions' }))
  cleanup()
  mount(series, null)
  expect(nextTo(await screen.findByRole('button', { name: 'Title actions' }))).toContainElement(screen.getByRole('button', { name: 'More actions' }))
})

test('a viewer gets no nine-dot button on the title page', async () => {
  signedInAs(false)
  mount(movie, null)
  await screen.findByRole('button', { name: /^Play/ })
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  expect(screen.queryByRole('button', { name: 'Title actions' })).toBeNull()
})

/* ---- phone width (760px and below) ---- */

const phoneWidth = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
const twoSeasons = { kind: 'series', series: { id: 's1', library_id: 'l1', title: 'Ashfall', year: 2024, genres: ['Drama'], seasons: [{ id: 'se1', number: 1 }, { id: 'se2', number: 2 }], ratings: [] } } as unknown as LoadedTitle
const guide = {
  seasons: [{ number: 1, title: 'Season 1' }, { number: 2, title: 'Season 2' }],
  items: [
    { id: 'e1', series_id: 's1', season_number: 1, number: 1, title: 'Pilot', overview: 'It starts.', air_date: '2024-01-02', runtime_s: 2700, availability: 'available', playable: true, files: [] },
    { id: 'e2', series_id: 's1', season_number: 1, number: 2, title: 'Second', availability: 'available', playable: true, files: [] },
    { id: 'e3', series_id: 's1', season_number: 2, number: 1, title: 'Return', availability: 'available', playable: true, files: [] },
  ],
}

test('phone: no hero; a header, then the season chips and the episodes in one list', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  expect(document.querySelector('.hero')).toBeNull()
  expect(screen.getByRole('banner', { name: 'Ashfall' })).toHaveClass('td-ph')
  const list = await screen.findByRole('region', { name: 'Episodes' })
  expect(list.querySelector('.td-chips')).not.toBeNull()
  await waitFor(() => expect(list.querySelectorAll('.td-pep')).toHaveLength(2))
  expect(list.querySelector('.td-ep')).toBeNull()
})

test('phone: a season chip swaps the episodes in place', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await screen.findByRole('button', { name: /Pilot/ })
  fireEvent.click(screen.getByRole('button', { name: 'Season 2' }))
  await screen.findByRole('button', { name: /Return/ })
  expect(screen.queryByRole('button', { name: /Pilot/ })).toBeNull()
})

test('phone: a row opens the episode sheet; Play plays that episode and closes it; Close closes it', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  const play = vi.fn<PlayFn>()
  mount(twoSeasons, null, play)
  fireEvent.click(await screen.findByRole('button', { name: /Pilot/ }))
  const sheet = await screen.findByRole('dialog', { name: 'S1 · E1' })
  expect(sheet).toHaveTextContent('Pilot')
  const head = sheet.querySelector('.drawer-head')!
  expect(head.querySelector('button')).toHaveAccessibleName('Close') // the X is the first control in the header
  expect(sheet).toHaveTextContent('It starts.')
  fireEvent.click(within(sheet).getByRole('button', { name: 'Play' }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: 'e1', startMs: 0 }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'S1 · E1' })).toBeNull())

  fireEvent.click(screen.getByRole('button', { name: /Second/ }))
  const again = await screen.findByRole('dialog', { name: 'S1 · E2' })
  fireEvent.click(within(again).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'S1 · E2' })).toBeNull())
})

test('phone: in a room, the host plays an episode from the sheet through the room', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: null, file_id: null, phase: 'idle' })
  mount(twoSeasons, l, play)
  fireEvent.click(await screen.findByRole('button', { name: /Second/ }))
  fireEvent.click(within(await screen.findByRole('dialog', { name: 'S1 · E2' })).getByRole('button', { name: 'Play' }))
  expect(l.send).toHaveBeenLastCalledWith({ t: 'set_item', item_id: 'e2' })
  expect(play).not.toHaveBeenCalled()
})

test('phone: the episode sheet offers every action of the wide screen episode menu', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: /Pilot/ }))
  const sheet = await screen.findByRole('dialog', { name: 'S1 · E1' })
  // Every action except Details: the sheet shows the details itself.
  const expected = episodeMenu({ watched: false, playFromStart: vi.fn(), toggleWatched: vi.fn(), onDetails: vi.fn(), download: vi.fn() })
    .flatMap((entry) => (entry !== 'separator' && 'label' in entry && entry.label !== 'Details…' ? [entry.label] : []))
  expect(expected.length).toBe(3)
  const subtitles = within(sheet).getByRole('button', { name: /^Subtitles/ })
  expect(subtitles).toHaveClass('la-act') // the same round action as Watched
  expect(within(sheet).getByRole('button', { name: 'Mark watched' })).toHaveClass('la-act')
  // Every icon action has a short label under it.
  const acts = sheet.querySelectorAll('.la-act')
  expect(acts.length).toBe(3)
  for (const act of acts) expect(act.querySelector('.la-label')?.textContent?.trim()).toBeTruthy()
  expect(within(sheet).getByRole('button', { name: 'Play' })).toBeInTheDocument()
  // Watched is a round action; the rest are behind More.
  fireEvent.click(within(sheet).getByRole('button', { name: 'More' }))
  const menu = await screen.findByRole('menu', { name: 'More for this episode' })
  for (const label of expected) {
    const inSheet = within(sheet).queryByRole('button', { name: label })
    const inMenu = within(menu).queryByRole('menuitem', { name: new RegExp(`^${label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`) })
    expect(inSheet ?? inMenu, label).not.toBeNull()
  }
})

test('phone: the title header has the Play row, then labelled round actions in one row', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  const row = await screen.findByRole('group', { name: 'Title actions' })
  const acts = row.querySelectorAll('.la-act')
  expect(acts.length).toBeGreaterThanOrEqual(2)
  for (const act of acts) expect(act.querySelector('.la-label')?.textContent?.trim(), act.getAttribute('aria-label') ?? '').toBeTruthy()
  expect(within(row).getByRole('button', { name: 'My list' })).toHaveTextContent('Watchlist')
  expect(within(row).getByRole('button', { name: 'More' })).toBeInTheDocument()
})

test('phone: a part watched episode shows its time left once (in Resume) and one progress bar', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue({ ...guide, items: guide.items.map((e) => e.id === 'e1' ? { ...e, files: [{ id: 'f1', playable: true, tracks: [{ type: 'video', codec: 'h264', width: 3840, height: 2160 }, { type: 'audio', codec: 'aac', channels: 2, default: true }] }] } : e) } as never)
  vi.mocked(loadSeriesProgress).mockResolvedValueOnce({ items: [{ episode_id: 'e1', position_ms: 1_200_000, duration_ms: 2_700_000, watched: false }], next_episode_id: 'e1' } as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: /Pilot/ }))
  const sheet = await screen.findByRole('dialog', { name: 'S1 · E1' })
  await waitFor(() => expect(within(sheet).getByRole('button', { name: /^Resume · / })).toBeInTheDocument())
  expect(sheet.textContent!.match(/left/g)).toHaveLength(1)
  expect(sheet.querySelectorAll('.td-prog')).toHaveLength(1)
  expect(within(sheet).getByRole('button', { name: 'Play from beginning' })).toHaveClass('la-side') // beside Resume
  // The file's facts are in the sheet's File section, not behind More.
  expect(within(sheet).getByRole('region', { name: 'File' })).toHaveTextContent('h264')
  fireEvent.click(within(sheet).getByRole('button', { name: 'More' }))
  const menu = await screen.findByRole('menu', { name: 'More for this episode' })
  expect(within(menu).queryByRole('menuitem', { name: /Details|File info/ })).toBeNull()
})

test('phone: neither the header nor the episode sheet has a Lounge action', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  expect(screen.queryByRole('button', { name: /Lounge/ })).toBeNull()
  fireEvent.click(await screen.findByRole('button', { name: /Pilot/ }))
  const sheet = await screen.findByRole('dialog', { name: 'S1 · E1' })
  expect(within(sheet).queryByRole('button', { name: /Lounge/ })).toBeNull()
})

/* ---- episode details ---- */

const credit = (name: string, extra: object) => ({ provider: 'tmdb', provider_id: name, credit_id: name, name, original_name: name, gender: 0, known_for_department: '', popularity: 0, profile_path: '', character: '', department: '', job: '', order: null, episode_count: 0, ...extra })
const fullPilot = {
  id: 'e1', title: 'Pilot', external_ids: { imdb: 'tt123' }, files: [],
  cast: [credit('Ana Lead', { character: 'Mara', order: 0 }), credit('Gus Guest', { character: 'Visitor', order: 500 })],
  crew: [credit('Dee Rector', { department: 'Directing', job: 'Director' }), credit('Wren Writer', { department: 'Writing', job: 'Writer' })],
}

test('wide: Details opens the panel with the credits; Next steps to the next episode; the row has no description toggle', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  vi.mocked(loadEpisode).mockImplementation(async (id) => (id === 'e1' ? fullPilot : { ...fullPilot, id, title: 'Second', cast: [], crew: [] }) as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: 'Details for Pilot' }))
  expect(screen.queryByRole('button', { name: /description/ })).toBeNull()
  const panel = await screen.findByRole('dialog', { name: 'S1 · E1' })
  expect(within(panel).getByText('It starts.')).toBeInTheDocument()
  await waitFor(() => expect(within(panel).getByText('Directed by').nextElementSibling).toHaveTextContent('Dee Rector'))
  expect(within(panel).getByText('Written by').nextElementSibling).toHaveTextContent('Wren Writer')
  expect(within(within(panel).getByRole('region', { name: 'Guest stars' })).getByText('Gus Guest')).toBeInTheDocument()
  expect(within(within(panel).getByRole('region', { name: 'Cast' })).getByText('Ana Lead')).toBeInTheDocument()
  expect(within(panel).getByRole('link', { name: 'IMDb' })).toHaveAttribute('href', 'https://www.imdb.com/title/tt123/')
  expect(within(panel).getByRole('button', { name: 'Previous episode' })).toBeDisabled()
  fireEvent.click(within(panel).getByRole('button', { name: 'Next episode' }))
  const next = await screen.findByRole('dialog', { name: 'S1 · E2' })
  await waitFor(() => expect(within(next).getByText('No cast or crew is known for this episode.')).toBeInTheDocument())
  expect(within(next).getByRole('button', { name: 'Next episode' })).toBeDisabled()
})

test('wide: a missing episode fetches its full details, shows the air date and Not downloaded once in its row', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue({
    ...guide,
    items: [
      ...guide.items,
      { id: 'e9', series_id: 's1', season_number: 1, number: 9, title: 'Lost', overview: 'Gone.', air_date: '2024-02-03', runtime_s: 1800, availability: 'missing', playable: false, files: [] },
    ],
  } as never)
  vi.mocked(loadEpisode).mockImplementation(async (id) => ({ ...fullPilot, id, title: 'Lost', external_ids: { imdb: 'tt999' } }) as never)
  mount(twoSeasons, null)
  await screen.findByRole('button', { name: 'Details for Lost' })
  const row = document.querySelector<HTMLElement>('[data-ep="1-9"]')!
  fireEvent.click(row.querySelector('.td-pick')!)
  expect(within(row).getAllByText('Not downloaded')).toHaveLength(1)
  fireEvent.click(within(row).getByRole('button', { name: 'Details for Lost' }))
  const panel = await screen.findByRole('dialog', { name: 'S1 · E9' })
  expect(loadEpisode).toHaveBeenCalledWith('e9')
  await waitFor(() => expect(within(panel).getByText('Directed by').nextElementSibling).toHaveTextContent('Dee Rector'))
  expect(within(within(panel).getByRole('region', { name: 'Guest stars' })).getByText('Gus Guest')).toBeInTheDocument()
  expect(within(panel).getByRole('link', { name: 'IMDb' })).toHaveAttribute('href', 'https://www.imdb.com/title/tt999/')
  expect(panel.querySelector('.td-hero-meta')).toHaveTextContent(/2024.*· 30 min · Not downloaded|Feb.*Not downloaded/)
  expect(within(panel).queryByRole('button', { name: /Mark watched|Play/ })).toBeNull()
})

test('wide: the episode menu opens the details too', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: 'Actions for Second' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: /^Details/ }))
  expect(await screen.findByRole('dialog', { name: 'S1 · E2' })).toBeInTheDocument()
})

/* ---- monitoring toggles (administrators) ---- */

type Call = { method: string; path: string; body: unknown }
/** moss for the monitoring tests: who is signed in, the series' flags, and the two PATCH routes (which can fail). */
function monitoringServer({ is_admin = true, fail = false, series = true } = {}) {
  const calls: Call[] = []
  let flags = {
    id: 's1', monitored: series,
    seasons: [{ id: 'se1', series_id: 's1', number: 1, monitored: true }, { id: 'se2', series_id: 's1', number: 2, monitored: false }],
    episodes: [
      { id: 'e1', series_id: 's1', season_id: 'se1', season: 1, number: 1, monitored: true },
      { id: 'e2', series_id: 's1', season_id: 'se1', season: 1, number: 2, monitored: false },
      { id: 'e3', series_id: 's1', season_id: 'se2', season: 2, number: 1, monitored: true },
    ],
  }
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0]!
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) as { monitored: boolean } : undefined
    calls.push({ method, path, body })
    if (path.endsWith('/auth/me')) return json(200, { id: 'u1', username: 'ada', display_name: 'Ada', is_admin })
    if (path === '/api/v1/admin/series/s1/monitoring') return json(200, flags)
    const season = path.match(/^\/api\/v1\/admin\/seasons\/(\w+)$/)?.[1]
    const episode = path.match(/^\/api\/v1\/admin\/episodes\/(\w+)$/)?.[1]
    if ((season || episode) && method === 'PATCH') {
      if (fail) return json(500, { error: { code: 'internal', message: 'boom' } })
      if (season) {
        flags = { ...flags, seasons: flags.seasons.map((s) => (s.id === season ? { ...s, monitored: body!.monitored } : s)) }
        return json(200, flags.seasons.find((s) => s.id === season))
      }
      flags = { ...flags, episodes: flags.episodes.map((e) => (e.id === episode ? { ...e, monitored: body!.monitored } : e)) }
      return json(200, flags.episodes.find((e) => e.id === episode))
    }
    return json(404, { error: { code: 'not_found', message: 'no' } })
  }))
  return { calls, patches: () => calls.filter((c) => c.method === 'PATCH'), gets: () => calls.filter((c) => c.path === '/api/v1/admin/series/s1/monitoring') }
}

const ROW: Record<string, string> = { Pilot: 'e1', Second: 'e2' }
const rowOf = (title: string) => document.querySelector(`[data-ep="${ROW[title]}"]`)!
/** The name of a monitoring toggle, and not of the Monitoring action in the nine-dot row. */
const TOGGLE = /^Monitor (episode|season|specials)/

const toggle = (name: string) => screen.getByRole('button', { name })

test('monitoring: an administrator toggles an episode; the request carries the new flag and the row dims', async () => {
  const server = monitoringServer()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  const first = await screen.findByRole('button', { name: 'Monitor episode 1' })
  expect(first).toHaveAttribute('aria-pressed', 'true')
  expect(rowOf('Pilot')).not.toHaveClass('is-unmonitored')
  // Episode 2 is not monitored: its toggle is not pressed and its row is dimmed.
  expect(toggle('Monitor episode 2')).toHaveAttribute('aria-pressed', 'false')
  expect(rowOf('Second')).toHaveClass('is-unmonitored')

  fireEvent.click(first)
  await waitFor(() => expect(toggle('Monitor episode 1')).toHaveAttribute('aria-pressed', 'false'))
  expect(rowOf('Pilot')).toHaveClass('is-unmonitored')
  await waitFor(() => expect(server.patches()).toEqual([{ method: 'PATCH', path: '/api/v1/admin/episodes/e1', body: { monitored: false } }]))
})

test('monitoring: a season toggle sends the flag, then reads the state again; an unmonitored season dims its episodes', async () => {
  const server = monitoringServer()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  const season1 = await screen.findByRole('button', { name: 'Monitor season 1' })
  expect(season1).toHaveAttribute('aria-pressed', 'true')
  expect(toggle('Monitor season 2')).toHaveAttribute('aria-pressed', 'false')
  const reads = server.gets().length

  fireEvent.click(season1)
  await waitFor(() => expect(toggle('Monitor season 1')).toHaveAttribute('aria-pressed', 'false'))
  await waitFor(() => expect(server.patches()).toEqual([{ method: 'PATCH', path: '/api/v1/admin/seasons/se1', body: { monitored: false } }]))
  await waitFor(() => expect(server.gets().length).toBe(reads + 1))
  // The episode flag is still on, but its season is off: the row dims.
  expect(toggle('Monitor episode 1')).toHaveAttribute('aria-pressed', 'true')
  expect(rowOf('Pilot')).toHaveClass('is-unmonitored')
})

test('monitoring: an unmonitored series dims every row', async () => {
  monitoringServer({ series: false })
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  expect(await screen.findByRole('button', { name: 'Monitor episode 1' })).toHaveAttribute('aria-pressed', 'true')
  expect(toggle('Monitor season 1')).toHaveAttribute('aria-pressed', 'true')
  expect(rowOf('Pilot')).toHaveClass('is-unmonitored')
  expect(rowOf('Second')).toHaveClass('is-unmonitored')
})

test('monitoring: a refused change rolls back and shows an error', async () => {
  const server = monitoringServer({ fail: true })
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: 'Monitor episode 1' }))
  expect(await screen.findByText(/Couldn't change the episode's monitoring/)).toBeTruthy()
  expect(toggle('Monitor episode 1')).toHaveAttribute('aria-pressed', 'true')
  expect(rowOf('Pilot')).not.toHaveClass('is-unmonitored')

  fireEvent.click(toggle('Monitor season 1'))
  expect(await screen.findByText(/Couldn't change the season's monitoring/)).toBeTruthy()
  expect(toggle('Monitor season 1')).toHaveAttribute('aria-pressed', 'true')
  expect(server.patches()).toHaveLength(2)
})

test('monitoring: phone rows get the toggle too', async () => {
  phoneWidth()
  monitoringServer()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  expect(await screen.findByRole('button', { name: 'Monitor episode 2' })).toHaveAttribute('aria-pressed', 'false')
  expect(rowOf('Second')).toHaveClass('is-unmonitored')
  expect(toggle('Monitor season 1')).toHaveAttribute('aria-pressed', 'true')
})

test('monitoring: a viewer sees no toggles and nothing is asked of the admin routes', async () => {
  const server = monitoringServer({ is_admin: false })
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await screen.findByRole('button', { name: 'Play Pilot' })
  await waitFor(() => expect(server.calls.some((c) => c.path.endsWith('/auth/me'))).toBe(true))
  expect(screen.queryByRole('button', { name: TOGGLE })).toBeNull()
  expect(document.querySelector('.is-unmonitored')).toBeNull()
  expect(server.gets()).toHaveLength(0)
})

test('monitoring: a film gets no toggles', async () => {
  monitoringServer()
  mount(movie, null)
  await screen.findByRole('button', { name: 'Title actions' })
  expect(screen.queryByRole('button', { name: TOGGLE })).toBeNull()
})

/* ---- the nine-dot actions in the phone's More menu ---- */

const openMore = async () => {
  fireEvent.click(within(screen.getByRole('group', { name: 'Title actions' })).getByRole('button', { name: 'More' }))
  return screen.findByRole('menu', { name: 'More actions' })
}
const menuLabels = (menu: HTMLElement) => within(menu).getAllByRole('menuitem').map((item) => item.textContent?.trim())

test('phone: an administrator finds the title actions at the end of More, in the nine-dot order', async () => {
  phoneWidth()
  signedInAs(true)
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  let menu = await openMore()
  await waitFor(() => expect(menuLabels(menu)).toEqual(['Mark all watched', 'Refresh metadata', 'Search Monitored', 'Manage Episodes', 'History', 'Series Monitoring', 'Edit', 'Delete']))
  expect(menu.querySelectorAll('[role="separator"]').length).toBeGreaterThanOrEqual(3)
  // A click opens the same dialog as on the desktop nine-dot row.
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'History' }))
  const stub = await screen.findByRole('alertdialog', { name: 'History' })
  expect(stub).toHaveTextContent('Coming soon.')
  fireEvent.click(within(stub).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('alertdialog', { name: 'History' })).toBeNull())
  menu = await openMore()
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Search Monitored' }))
  expect(await screen.findByRole('alertdialog', { name: 'Search Monitored' })).toHaveTextContent('Search for all the episodes that are monitored?')
})

test('phone: a film gets the film actions in More', async () => {
  phoneWidth()
  signedInAs(true)
  mount(movie, null)
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  const menu = await openMore()
  await waitFor(() => expect(menuLabels(menu).slice(-6)).toEqual(['Search Movie', 'Manage Files', 'History', 'Monitoring', 'Edit', 'Delete']))
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Search Movie' }))
  expect(await screen.findByRole('alertdialog', { name: 'Search Movie' })).toHaveTextContent('Search for this movie?')
})

test('phone: a viewer gets no title actions in More', async () => {
  phoneWidth()
  signedInAs(false)
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  const menu = await openMore()
  expect(menuLabels(menu)).toEqual(['Mark all watched', 'Refresh metadata'])
})
