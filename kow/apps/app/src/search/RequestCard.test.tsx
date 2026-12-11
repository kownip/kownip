// The quick info card and the Request dialog: the card's states, the quick request body, the dialog's body per kind,
// the single-server dropdown, the advanced fields only with `request_advanced`, and moss's refusals.
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider, ToastProvider, type SearchHit } from '@kow/shared'
import { RequestActions, RequestCard } from './RequestCard'
import { RequestDialog } from './RequestDialog'
import { draftFrom, folderProblem, requestBody, requestStateText } from './requests'
import type { RequestOptions, TitleRequest } from '../queries/requests'
import { acquisitionClient } from '../testAcquisition'

beforeEach(() => { vi.stubGlobal('scrollTo', vi.fn()) })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const FILM_HIT: SearchHit = { kind: 'movie', id: 'm1', title: 'Night Train', subtitle: '2020', tier: 'exact', matched: 'title', discovery: true, year: 2020 }
const SERIES_HIT: SearchHit = { kind: 'series', id: 's1', title: 'Ashfall', subtitle: '2019', tier: 'exact', matched: 'title', discovery: true, year: 2019 }

const meta = (id: string, kind: 'movie' | 'series', libraryItems: unknown[] = []) => ({
  id, kind, provider: 'tmdb', provider_id: '1', title: kind === 'movie' ? 'Night Train' : 'Ashfall', year: kind === 'movie' ? 2020 : 2019,
  runtime_s: 8100, content_rating: 'PG-13', overview: 'A train at night.', genres: ['Drama', 'Mystery'], keywords: [], production_companies: [],
  networks: [], detailed: true, fetched_at: '2026-11-01T00:00:00Z', aliases: [], library_items: libraryItems,
})

const DEFAULTS = { library_id: 'tv', profile_id: 'p1', client_id: null, tags: [], folder: null, search: true }
const GUIDE_SEASONS = [
  { number: 0, name: 'Specials', episode_count: 2, air_date: null },
  { number: 1, name: 'Season 1', episode_count: 10, air_date: '2019-04-01' },
  { number: 2, name: 'Season 2', episode_count: 8, air_date: '2021-04-01' },
]
const SERIES_OPTIONS = (advanced: boolean, animeSeasons = GUIDE_SEASONS): RequestOptions => ({
  metadata_id: 's1', kind: 'series', advanced,
  libraries: [
    { id: 'tv', name: 'TV', profile_id: 'p1', default: true, seasons: GUIDE_SEASONS },
    { id: 'anime', name: 'Anime', profile_id: 'p2', default: false, seasons: animeSeasons },
  ],
  profiles: advanced ? [{ id: 'p1', name: 'HD-1080p', default: true }, { id: 'p2', name: 'Ultra-HD', default: false }] : [],
  clients: advanced ? [{ id: 'c1', name: 'SABnzbd', protocol: 'usenet', default: true }] : [],
  tags: advanced ? ['anime', 'kids'] : [],
  seasons: GUIDE_SEASONS,
  defaults: { ...DEFAULTS, monitor: 'all', monitor_new_seasons: 'all', series_type: 'standard', minimum_availability: null, seasons: [1, 2] },
})
const FILM_OPTIONS = (advanced: boolean): RequestOptions => ({
  metadata_id: 'm1', kind: 'movie', advanced,
  libraries: [{ id: 'films', name: 'Films', profile_id: 'p1', default: true, seasons: [] }],
  profiles: advanced ? [{ id: 'p1', name: 'HD-1080p', default: true }, { id: 'p2', name: 'Ultra-HD', default: false }] : [],
  clients: advanced ? [{ id: 'c1', name: 'SABnzbd', protocol: 'usenet', default: true }] : [],
  tags: [],
  seasons: [],
  defaults: { ...DEFAULTS, library_id: 'films', monitor: null, monitor_new_seasons: null, series_type: null, minimum_availability: 'released', seasons: [] },
})

const created = (state: string) => ({
  id: 'r1', user_id: 'u1', requested_by: 'Ada', metadata_id: 'm1', title: 'Night Train', year: 2020, kind: 'movie', library_id: 'films',
  profile_id: 'p1', season: null, episodes: [], state, reason: null, grab_id: null, approved_by: null, searched_at: null,
  created_at: '2026-11-26T10:00:00Z', updated_at: '2026-11-26T10:00:00Z', options: {}, title_id: null, searching: false,
  next_search_at: null, job_id: null, episodes_total: null, episodes_covered: null,
})

type Call = { method: string; path: string; query: string; body?: unknown }
type Answer = [number, unknown?]
/** A fixed answer, or a function that gives one (for an answer that changes or waits). */
type Reply = Answer | (() => Answer | Promise<Answer>)
function server(answers: Record<string, Reply> = {}) {
  const calls: Call[] = []
  const fixed: Record<string, Reply> = {
    'GET /api/v1/auth/me': [200, { id: 'u1', username: 'ada', display_name: 'Ada', is_admin: true }],
    'GET /api/v1/metadata/m1': [200, meta('m1', 'movie')],
    'GET /api/v1/metadata/s1': [200, meta('s1', 'series')],
    'GET /api/v1/requests': [200, { items: [] }],
    'POST /api/v1/requests': [201, created('pending')],
  }
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const [path = '', query = ''] = String(url).split('?')
    const method = init?.method ?? 'GET'
    calls.push({ method, path, query, body: init?.body ? JSON.parse(String(init.body)) : undefined })
    const reply = answers[`${method} ${path}`] ?? fixed[`${method} ${path}`] ?? [404, { error: { code: 'not_found', message: 'no' } }]
    const answer = typeof reply === 'function' ? await reply() : reply
    return new Response(JSON.stringify(answer[1] ?? {}), { status: answer[0] })
  }))
  return {
    posts: () => calls.filter((c) => c.method === 'POST').map((c) => c.body),
    gets: (path: string) => calls.filter((c) => c.method === 'GET' && c.path === path).length,
  }
}
const refuse = (status: number, code: string, message: string, details?: unknown): Answer => [status, { error: { code, message, details } }]

function mount(node: React.ReactNode) {
  render(
    <QueryClientProvider client={acquisitionClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider><MemoryRouter><ToastProvider>{node}</ToastProvider></MemoryRouter></AuthProvider>
    </QueryClientProvider>,
  )
}
const foot = () => document.querySelector<HTMLElement>('.drawer.tdlg .drawer-foot')!
const footButton = (name: string | RegExp) => within(foot()).getByRole('button', { name })
/** The Request dialog's second view. */
const openMore = async () => fireEvent.click(await screen.findByRole('button', { name: 'More options' }))
const done = () => fireEvent.click(footButton('Done'))
/** The columns of a season's row: name, episodes, year. */
const seasonRow = (name: string) => [...screen.getByRole('checkbox', { name }).closest('label')!.children].slice(1).map((cell) => cell.textContent)

/* ---- the card ---- */

test('card, not requested: shows the facts and both request actions', async () => {
  server()
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  expect(await screen.findByText('A train at night.')).toBeInTheDocument()
  expect(screen.getByText('2020 · Movie · PG-13 · 2h 15m')).toBeInTheDocument()
  expect(screen.getByText('Drama, Mystery')).toBeInTheDocument()
  expect(screen.getByRole('status')).toHaveTextContent('Not in your library. Not requested.')
  await waitFor(() => expect(footButton('Quick request')).toBeEnabled())
  expect(footButton('Request…')).toBeEnabled()
})

test('card: the poster is asked of moss at the width it is drawn, a provider picture stays as it is', async () => {
  vi.stubGlobal('devicePixelRatio', 2)
  server({ 'GET /api/v1/metadata/m1': [200, { ...meta('m1', 'movie'), poster_url: '/images/movies/m1/poster' }] })
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  await waitFor(() => expect(document.querySelector('img.rqc-poster')).toHaveAttribute('src', '/images/movies/m1/poster?w=320'))
  cleanup()
  server({ 'GET /api/v1/metadata/m1': [200, { ...meta('m1', 'movie'), poster_url: 'https://img.example/p.jpg' }] })
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  await waitFor(() => expect(document.querySelector('img.rqc-poster')).toHaveAttribute('src', 'https://img.example/p.jpg'))
})

test('card, available: links to the title and has no request actions', async () => {
  server({ 'GET /api/v1/metadata/m1': [200, meta('m1', 'movie', [{ kind: 'movie', id: 't9', library_id: 'films' }])] })
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  expect(await screen.findByText('In your library.')).toBeInTheDocument()
  expect(within(foot()).getByRole('link', { name: 'Open' })).toHaveAttribute('href', '/title/t9')
  expect(within(foot()).queryByRole('button', { name: 'Quick request' })).toBeNull()
  expect(within(foot()).queryByRole('button', { name: 'Request…' })).toBeNull()
})

test('card, requested: shows the status and has no request actions', async () => {
  server({ 'GET /api/v1/requests': [200, { items: [created('wanted')] }] })
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  expect(await screen.findByText('Requested. kownip searches until it finds a release.')).toBeInTheDocument()
  expect(within(foot()).queryByRole('button', { name: 'Quick request' })).toBeNull()
  expect(within(foot()).queryByRole('button', { name: 'Request…' })).toBeNull()
})

test('card: a declined request does not block a new one', async () => {
  server({ 'GET /api/v1/requests': [200, { items: [created('declined')] }] })
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  await waitFor(() => expect(footButton('Quick request')).toBeEnabled())
})

test('quick request sends only the metadata id, then shows the request state', async () => {
  const moss = server()
  mount(<RequestCard hit={SERIES_HIT} onClose={vi.fn()} />)
  await waitFor(() => expect(footButton('Quick request')).toBeEnabled())
  fireEvent.click(footButton('Quick request'))
  await waitFor(() => expect(moss.posts()).toEqual([{ metadata_id: 's1' }]))
  expect(await screen.findAllByText('Requested. Waiting for approval.')).not.toHaveLength(0)
})

test('quick request: a refusal shows in the footer', async () => {
  server({ 'POST /api/v1/requests': refuse(400, 'invalid_request', 'No library can hold this title.') })
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  await waitFor(() => expect(footButton('Quick request')).toBeEnabled())
  fireEvent.click(footButton('Quick request'))
  expect(await within(foot()).findByRole('alert')).toHaveTextContent('No library can hold this title.')
})

test('Request… opens the Request dialog in place of the card', async () => {
  server({ 'GET /api/v1/requests/options': [200, FILM_OPTIONS(false)] })
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  await waitFor(() => expect(footButton('Request…')).toBeEnabled())
  fireEvent.click(footButton('Request…'))
  expect(await screen.findByRole('dialog', { name: 'Request movie' })).toBeInTheDocument()
  expect(await screen.findByRole('group', { name: 'Library: Films' })).toBeInTheDocument()
})

/* ---- one request in flight per title, and moss's answers ---- */

/** A POST answer that waits until `release` is called. */
function held(answer: Answer) {
  let release = () => {}
  const wait = new Promise<void>((resolve) => { release = resolve })
  return { reply: async (): Promise<Answer> => { await wait; return answer }, release: () => release() }
}

test('a request in flight in one component disables the request buttons of the others for that title', async () => {
  const post = held([201, created('pending')])
  const moss = server({ 'POST /api/v1/requests': post.reply, 'GET /api/v1/requests/options': [200, FILM_OPTIONS(false)] })
  mount(<>
    <RequestCard hit={FILM_HIT} onClose={vi.fn()} />
    <section aria-label="Discover"><RequestActions metadataId="m1" title="Night Train" /></section>
  </>)
  const discover = () => within(screen.getByRole('region', { name: 'Discover' }))
  await waitFor(() => expect(discover().getByRole('button', { name: 'Quick request' })).toBeEnabled())
  await waitFor(() => expect(footButton('Quick request')).toBeEnabled())
  fireEvent.click(discover().getByRole('button', { name: 'Quick request' }))
  await waitFor(() => expect(footButton('Quick request')).toBeDisabled())
  expect(footButton('Request…')).toBeDisabled()
  expect(discover().getByRole('button', { name: 'Request…' })).toBeDisabled()
  post.release()
  await waitFor(() => expect(moss.posts()).toHaveLength(1))
})

test('a request in flight elsewhere disables the Request button of the dialog', async () => {
  const post = held([201, created('pending')])
  server({ 'POST /api/v1/requests': post.reply, 'GET /api/v1/requests/options': [200, FILM_OPTIONS(false)] })
  mount(<>
    <RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />
    <section aria-label="Discover"><RequestActions metadataId="m1" title="Night Train" /></section>
  </>)
  await waitFor(() => expect(footButton('Request')).toBeEnabled())
  const discover = within(screen.getByRole('region', { name: 'Discover' }))
  fireEvent.click(await discover.findByRole('button', { name: 'Quick request' }))
  await waitFor(() => expect(footButton('Request')).toBeDisabled())
  post.release()
})

test('a request moss added to the library: the toast says so, Open goes to the title, and the details are read again', async () => {
  const moss = server({ 'POST /api/v1/requests': [201, { ...created('wanted'), title_id: 't5', searching: true }] })
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  await waitFor(() => expect(footButton('Quick request')).toBeEnabled())
  const before = moss.gets('/api/v1/metadata/m1')
  fireEvent.click(footButton('Quick request'))
  expect(await screen.findByText('Added to your library. Searching for releases.')).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Open' })).toBeInTheDocument()
  await waitFor(() => expect(moss.gets('/api/v1/metadata/m1')).toBeGreaterThan(before))
})

test('a 200 answer (an open request already covers it) says "Already requested."', async () => {
  // The open record is a Quick request that moss has not split per season yet.
  const record = { ...created('wanted'), metadata_id: 's1', kind: 'episode', season: null }
  let open = false
  server({
    'GET /api/v1/requests': () => [200, { items: open ? [record] : [] }],
    'POST /api/v1/requests': () => { open = true; return [200, record] },
  })
  mount(<RequestCard hit={SERIES_HIT} onClose={vi.fn()} />)
  await waitFor(() => expect(footButton('Quick request')).toBeEnabled())
  fireEvent.click(footButton('Quick request'))
  expect(await screen.findByText('Already requested.')).toBeInTheDocument()
  expect(await screen.findByText('Requested. kownip searches until it finds a release.')).toBeInTheDocument()
})

test('request_exists: "Already requested.", and the reloaded list shows the open request', async () => {
  let open = false
  server({
    'GET /api/v1/requests': () => [200, { items: open ? [created('wanted')] : [] }],
    'POST /api/v1/requests': () => { open = true; return refuse(409, 'request_exists', 'exists', { request_id: 'r1' }) },
  })
  mount(<RequestCard hit={FILM_HIT} onClose={vi.fn()} />)
  await waitFor(() => expect(footButton('Quick request')).toBeEnabled())
  fireEvent.click(footButton('Quick request'))
  expect(await screen.findByText('Already requested.')).toBeInTheDocument()
  expect(await screen.findByText('Requested. kownip searches until it finds a release.')).toBeInTheDocument()
  expect(within(foot()).queryByRole('button', { name: 'Quick request' })).toBeNull()
})

/* ---- the dialog ---- */

test('dialog: the server dropdown shows the one server and is disabled', async () => {
  server({ 'GET /api/v1/requests/options': [200, FILM_OPTIONS(true)] })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  await openMore()
  const serverPick = await screen.findByRole('group', { name: /^Server: / })
  expect(serverPick).toHaveAttribute('aria-disabled', 'true')
  expect(screen.getByText('kownip knows one server.')).toBeInTheDocument()
})

test('dialog without request_advanced: only the library and the seasons, and the body has only those', async () => {
  const moss = server({ 'GET /api/v1/requests/options': [200, SERIES_OPTIONS(false)] })
  mount(<RequestDialog metadataId="s1" title="Ashfall" onClose={vi.fn()} />)
  expect(await screen.findByRole('button', { name: 'Library: TV' })).toBeInTheDocument()
  for (const name of [/^Quality profile/, /^Download client/, /^Monitor/, /^Series type/]) expect(screen.queryByRole('button', { name })).toBeNull()
  expect(screen.queryByLabelText('Tags')).toBeNull()
  expect(screen.queryByLabelText('Folder name')).toBeNull()
  expect(screen.queryByRole('switch', { name: 'Search now' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'More options' })).toBeNull()
  // Specials are not picked by default; seasons 1 and 2 are.
  expect(screen.getByRole('checkbox', { name: 'Specials' })).not.toBeChecked()
  expect(screen.getByRole('checkbox', { name: 'Season 1' })).toBeChecked()
  expect(seasonRow('Season 1')).toEqual(['Season 1', '10 episodes', '2019'])
  fireEvent.click(screen.getByRole('checkbox', { name: 'Season 2' }))
  fireEvent.click(screen.getByRole('button', { name: 'Library: TV' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Anime' }))
  fireEvent.click(footButton('Request'))
  await waitFor(() => expect(moss.posts()).toEqual([{ metadata_id: 's1', library_id: 'anime', seasons: [1] }]))
})

test('dialog: the seasons follow the library, so a library holding the series in absolute order lists its own', async () => {
  const absolute = [{ number: 1, name: 'Season 1', episode_count: 18, air_date: '2019-04-01' }]
  const moss = server({ 'GET /api/v1/requests/options': [200, SERIES_OPTIONS(false, absolute)] })
  mount(<RequestDialog metadataId="s1" title="Ashfall" onClose={vi.fn()} />)
  await screen.findByRole('checkbox', { name: 'Season 1' })
  expect(seasonRow('Season 1')).toEqual(['Season 1', '10 episodes', '2019'])
  fireEvent.click(screen.getByRole('button', { name: 'Library: TV' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Anime' }))
  await waitFor(() => expect(seasonRow('Season 1')).toEqual(['Season 1', '18 episodes', '2019']))
  expect(screen.queryByRole('checkbox', { name: 'Season 2' })).toBeNull()
  expect(screen.getByRole('checkbox', { name: 'Season 1' })).toBeChecked()
  fireEvent.click(footButton('Request'))
  await waitFor(() => expect(moss.posts()).toEqual([{ metadata_id: 's1', library_id: 'anime', seasons: [1] }]))
})

test('dialog: a series with no season picked cannot be requested', async () => {
  server({ 'GET /api/v1/requests/options': [200, SERIES_OPTIONS(false)] })
  mount(<RequestDialog metadataId="s1" title="Ashfall" onClose={vi.fn()} />)
  // Partly picked (no specials): the first click picks every season, the second clears them.
  fireEvent.click(await screen.findByRole('checkbox', { name: 'All seasons' }))
  expect(screen.getByRole('checkbox', { name: 'Specials' })).toBeChecked()
  fireEvent.click(screen.getByRole('checkbox', { name: 'All seasons' }))
  expect(footButton('Select seasons')).toBeDisabled()
  expect(within(foot()).queryByRole('button', { name: 'Request' })).toBeNull()
  fireEvent.click(screen.getByRole('checkbox', { name: 'Season 2' }))
  expect(footButton('Request')).toBeEnabled()
})

test('dialog, series with request_advanced: the body has the changed advanced fields', async () => {
  const moss = server({ 'GET /api/v1/requests/options': [200, SERIES_OPTIONS(true)] })
  mount(<RequestDialog metadataId="s1" title="Ashfall" onClose={vi.fn()} />)
  fireEvent.click(await screen.findByRole('button', { name: 'Quality profile: HD-1080p' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Ultra-HD' }))
  fireEvent.change(screen.getByLabelText('Tags'), { target: { value: 'kids' } })
  await openMore()
  fireEvent.click(screen.getByRole('button', { name: 'Download client: Automatic' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'SABnzbd (Usenet)' }))
  fireEvent.click(screen.getByRole('button', { name: 'Monitor: All Episodes' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Future Episodes' }))
  fireEvent.click(screen.getByRole('button', { name: 'Monitor new seasons: All Seasons' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'None' }))
  fireEvent.click(screen.getByRole('button', { name: 'Series type: Standard' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Anime' }))
  fireEvent.change(screen.getByLabelText('Folder name'), { target: { value: 'Ashfall (2019)' } })
  fireEvent.click(screen.getByRole('switch', { name: 'Search now' }))
  expect(screen.queryByRole('button', { name: /^Minimum availability/ })).toBeNull()
  done()
  fireEvent.click(footButton('Request'))
  await waitFor(() => expect(moss.posts()).toEqual([{
    metadata_id: 's1', library_id: 'tv', seasons: [1, 2], profile_id: 'p2', client_id: 'c1', tags: ['kids'], folder: 'Ashfall (2019)',
    search: false, monitor: 'future', monitor_new_seasons: 'none', series_type: 'anime',
  }]))
})

test('dialog, film with request_advanced: minimum availability and no series fields', async () => {
  const moss = server({ 'GET /api/v1/requests/options': [200, FILM_OPTIONS(true)] })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  await openMore()
  fireEvent.click(await screen.findByRole('button', { name: 'Minimum availability: Released' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'In Cinemas' }))
  expect(screen.queryByRole('button', { name: /^Monitor/ })).toBeNull()
  expect(screen.queryByRole('button', { name: /^Series type/ })).toBeNull()
  done()
  expect(screen.queryByRole('group', { name: 'Seasons' })).toBeNull()
  fireEvent.click(footButton('Request'))
  await waitFor(() => expect(moss.posts()).toEqual([{ metadata_id: 'm1', library_id: 'films', minimum_availability: 'in_cinemas' }]))
})

test('dialog: a bad folder name is refused before it is sent', async () => {
  const moss = server({ 'GET /api/v1/requests/options': [200, FILM_OPTIONS(true)] })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  await openMore()
  fireEvent.change(await screen.findByLabelText('Folder name'), { target: { value: 'Films/Night Train' } })
  expect(screen.getByRole('alert')).toHaveTextContent('cannot contain "/"')
  done()
  expect(screen.getByRole('button', { name: 'More options' })).toHaveAccessibleDescription('Check the folder name.')
  expect(footButton('Request')).toBeDisabled()
  expect(moss.posts()).toEqual([])
})

test('dialog: folder_taken shows under the folder field', async () => {
  server({
    'GET /api/v1/requests/options': [200, FILM_OPTIONS(true)],
    'POST /api/v1/requests': refuse(409, 'folder_taken', 'taken', { field: 'folder', path: 'Night Train (2020)' }),
  })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  await openMore()
  fireEvent.change(await screen.findByLabelText('Folder name'), { target: { value: 'Night Train (2020)' } })
  done()
  expect(screen.queryByLabelText('Folder name')).toBeNull()
  fireEvent.click(footButton('Request'))
  expect(await screen.findByText('The folder "Night Train (2020)" holds other files. Choose another folder.')).toBeInTheDocument()
  expect(screen.getByRole('dialog', { name: 'More options' })).toBeInTheDocument()
  expect(screen.getByLabelText('Folder name')).toHaveFocus()
})

test('dialog: an invalid client shows under the client field', async () => {
  server({
    'GET /api/v1/requests/options': [200, FILM_OPTIONS(true)],
    'POST /api/v1/requests': refuse(400, 'invalid_request', 'The download client cannot take this title.', { field: 'client_id' }),
  })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  await openMore()
  fireEvent.click(await screen.findByRole('button', { name: 'Download client: Automatic' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'SABnzbd (Usenet)' }))
  done()
  fireEvent.click(footButton('Request'))
  expect(await screen.findByText('The download client cannot take this title.')).toBeInTheDocument()
  expect(within(foot()).queryByRole('alert')).toBeNull()
})

test('dialog: missing_permission names the field in the footer', async () => {
  server({
    'GET /api/v1/requests/options': [200, FILM_OPTIONS(true)],
    'POST /api/v1/requests': refuse(403, 'missing_permission', 'no', { permission: 'request_advanced', field: 'minimum_availability' }),
  })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  await openMore()
  fireEvent.click(await screen.findByRole('button', { name: 'Minimum availability: Released' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Announced' }))
  done()
  fireEvent.click(footButton('Request'))
  expect(await within(foot()).findByRole('alert')).toHaveTextContent('You do not have permission to set the minimum availability.')
})

test('dialog: options that cannot load show the reason', async () => {
  server({ 'GET /api/v1/requests/options': refuse(400, 'invalid_request', 'Unknown title.') })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  expect(await screen.findByRole('alert')).toHaveTextContent('Unknown title.')
  expect(footButton('Request')).toBeDisabled()
})

/* ---- the dialog's two views ---- */

const ADVANCED_SELECTS = [/^Download client/, /^Monitor:/, /^Monitor new seasons/, /^Series type/]

test('dialog: the advanced fields are in More options, not in the first view, and Tags are in the first view', async () => {
  server({ 'GET /api/v1/requests/options': [200, SERIES_OPTIONS(true)] })
  mount(<RequestDialog metadataId="s1" title="Ashfall" onClose={vi.fn()} />)
  expect(await screen.findByRole('dialog', { name: 'Request series' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Quality profile: HD-1080p' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'More options' })).toHaveAccessibleDescription('Download client, monitoring, folder name')
  expect(screen.getByLabelText('Tags')).toBeInTheDocument()
  for (const name of ADVANCED_SELECTS) expect(screen.queryByRole('button', { name })).toBeNull()
  expect(screen.queryByLabelText('Folder name')).toBeNull()
  expect(screen.queryByRole('switch', { name: 'Search now' })).toBeNull()
  expect(screen.queryByRole('group', { name: /^Server: / })).toBeNull()

  await openMore()
  expect(screen.getByRole('dialog', { name: 'More options' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Download client: Automatic' })).toHaveFocus()
  for (const name of ADVANCED_SELECTS) expect(screen.getByRole('button', { name })).toBeInTheDocument()
  expect(screen.getByLabelText('Folder name')).toBeInTheDocument()
  expect(screen.queryByLabelText('Tags')).toBeNull()
  expect(screen.getByRole('switch', { name: 'Search now' })).toBeInTheDocument()
  expect(screen.queryByRole('checkbox', { name: 'Season 1' })).toBeNull()
  expect(within(foot()).queryByRole('button', { name: 'Request' })).toBeNull()
})

test.each([
  ['Escape', () => fireEvent.keyDown(screen.getByLabelText('Folder name'), { key: 'Escape' })],
  ['a close request', () => fireEvent(screen.getByRole('dialog'), new Event('cancel', { cancelable: true }))],
  ['the back arrow', () => fireEvent.click(screen.getByRole('button', { name: 'Back to the request' }))],
])('dialog: %s in More options goes back to the request and keeps the choices', async (_how, close) => {
  const moss = server({ 'GET /api/v1/requests/options': [200, SERIES_OPTIONS(true)] })
  const onClose = vi.fn()
  mount(<RequestDialog metadataId="s1" title="Ashfall" onClose={onClose} />)
  fireEvent.click(await screen.findByRole('checkbox', { name: 'Season 2' }))
  // A tag that is typed and not added stays too.
  fireEvent.change(screen.getByLabelText('Tags'), { target: { value: 'kids' } })
  await openMore()
  fireEvent.click(screen.getByRole('switch', { name: 'Search now' }))
  close()
  expect(onClose).not.toHaveBeenCalled()
  expect(screen.getByRole('dialog', { name: 'Request series' })).toBeInTheDocument()
  const more = screen.getByRole('button', { name: 'More options' })
  expect(more).toHaveFocus()
  expect(more).toHaveAccessibleDescription('Changed: Search now')
  expect(screen.getByRole('checkbox', { name: 'Season 2' })).not.toBeChecked()
  expect(screen.getByLabelText('Tags')).toHaveValue('kids')
  fireEvent.click(footButton('Request'))
  await waitFor(() => expect(moss.posts()).toEqual([{ metadata_id: 's1', library_id: 'tv', seasons: [1], tags: ['kids'], search: false }]))
})

test('dialog: on a phone a close in More options closes the whole dialog, and the back arrow goes back', async () => {
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: query === '(max-width: 760px)', addEventListener: vi.fn(), removeEventListener: vi.fn() }))
  server({ 'GET /api/v1/requests/options': [200, FILM_OPTIONS(true)] })
  const onClose = vi.fn()
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={onClose} />)
  await openMore()
  fireEvent.click(screen.getByRole('button', { name: 'Back to the request' }))
  expect(onClose).not.toHaveBeenCalled()
  await openMore()
  fireEvent.keyDown(screen.getByLabelText('Folder name'), { key: 'Escape' })
  expect(onClose).toHaveBeenCalledTimes(1)
})

test('dialog: a typed tag that is not valid is shown on the first view and is not sent', async () => {
  const moss = server({ 'GET /api/v1/requests/options': [200, FILM_OPTIONS(true)] })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  fireEvent.change(await screen.findByLabelText('Tags'), { target: { value: 'not_valid!' } })
  fireEvent.click(footButton('Request'))
  expect(screen.getByRole('dialog', { name: 'Request movie' })).toBeInTheDocument()
  expect(screen.getByRole('alert')).toBeInTheDocument()
  expect(screen.getByLabelText('Tags')).toHaveFocus()
  expect(moss.posts()).toEqual([])
})

test('dialog: the poster of the title is behind the header, and a title without one has no picture', async () => {
  vi.stubGlobal('devicePixelRatio', 1)
  server({
    'GET /api/v1/requests/options': [200, FILM_OPTIONS(false)],
    'GET /api/v1/metadata/m1': [200, { ...meta('m1', 'movie'), poster_url: '/images/movies/m1/poster' }],
  })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  await waitFor(() => expect(document.querySelector('.drawer img')).toHaveAttribute('src', '/images/movies/m1/poster?w=960'))
  cleanup()
  const moss = server({ 'GET /api/v1/requests/options': [200, FILM_OPTIONS(false)] })
  mount(<RequestDialog metadataId="m1" title="Night Train" onClose={vi.fn()} />)
  await screen.findByRole('dialog', { name: 'Request movie' })
  await waitFor(() => expect(moss.gets('/api/v1/metadata/m1')).toBe(1))
  expect(document.querySelector('.drawer img')).toBeNull()
})

/* ---- the body and the folder rule ---- */

test('requestBody: the defaults give the library and seasons only', () => {
  const o = SERIES_OPTIONS(true)
  expect(requestBody(o, draftFrom(o))).toEqual({ metadata_id: 's1', library_id: 'tv', seasons: [1, 2] })
  const f = FILM_OPTIONS(true)
  expect(requestBody(f, draftFrom(f))).toEqual({ metadata_id: 'm1', library_id: 'films' })
})

test('requestBody: the library profile is not sent as a pick, and advanced fields never go without the permission', () => {
  const o = SERIES_OPTIONS(true)
  expect(requestBody(o, { ...draftFrom(o), library_id: 'anime', profile_id: 'p2' })).toEqual({ metadata_id: 's1', library_id: 'anime', seasons: [1, 2] })
  const basic = SERIES_OPTIONS(false)
  expect(requestBody(basic, { ...draftFrom(basic), search: false, monitor: 'none', folder: 'X' })).toEqual({ metadata_id: 's1', library_id: 'tv', seasons: [1, 2] })
})

test('folderProblem: one path segment', () => {
  expect(folderProblem('')).toBeNull()
  expect(folderProblem('Night Train (2020)')).toBeNull()
  expect(folderProblem('.')).toMatch(/"\."/)
  expect(folderProblem('..')).toMatch(/"\.\."/)
  expect(folderProblem('a\\b')).toMatch(/cannot contain/)
  expect(folderProblem('a\u0001b')).toMatch(/control/)
  expect(folderProblem('é'.repeat(128))).toMatch(/too long/)
})

test('requestStateText: a series request adds its episode count; a partly found one reads Not found yet with the reason and the next try', () => {
  const now = Date.parse('2026-11-27T12:00:00Z')
  const r = (over: object) => ({ ...created('wanted'), kind: 'episode', ...over }) as unknown as TitleRequest
  expect(requestStateText(r({ state: 'grabbed', episodes_total: 12, episodes_covered: 6 }), now)).toBe('Found a release; downloading. 6 of 12 episodes.')
  expect(requestStateText(r({ episodes_total: 12, episodes_covered: 8, reason: 'No release found yet for 4 of 12 episodes (E2–E5)', next_search_at: '2026-11-27T12:10:00Z' }), now))
    .toBe('Not found yet. No release found yet for 4 of 12 episodes (E2–E5). Tries again in 10 min. 8 of 12 episodes.')
  expect(requestStateText(r({ episodes_total: 12, episodes_covered: 0 }), now)).toBe('Requested. kownip searches until it finds a release. 0 of 12 episodes.')
  // A film and a single episode: no count.
  expect(requestStateText(created('grabbed') as unknown as TitleRequest, now)).toBe('Found a release; downloading.')
  expect(requestStateText(r({ state: 'grabbed', episodes_total: 1, episodes_covered: 0 }), now)).toBe('Found a release; downloading.')
})
