import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { acquisitionClient } from '../../testAcquisition'

const T = '2026-01-01T00:00:00Z'

const clientBase = {
  id: 'c1', name: 'SAB', kind: 'sabnzbd', protocol: 'usenet', host: 'sab.lan', port: 8080, use_tls: false, url_base: '', username: '',
  secret_set: true, secret_problem: null as string | null, category: 'kownip', priority: 1, enabled: true, remove_completed: true, remove_failed: true,
  watch_folder: '', completed_folder: '', on_demand: false, seed_ratio: null, seed_minutes: null, connections: null as number | null, verify: null as 'full' | 'sample' | null,
  on_unhealthy: null as 'research' | 'remove' | 'nothing' | null, repair: null as 'on' | 'off' | null, created_at: T, updated_at: T,
}

/** moss's indexer, client, mapping, search, grab, blocklist and request routes, in memory. */
type Dependents = { files: number; episodes: number; movies: number; open_grabs: number }
const NO_DEPENDENTS: Dependents = { files: 0, episodes: 0, movies: 0, open_grabs: 0 }

/** `dependents`: what `GET .../dependents` answers. `conflict`: the counts of a 409 `client_has_dependents` that a
    DELETE or PUT without `?dependents=` gets. */
function fakeServer(extraClients: Record<string, unknown>[] = [], extraQueue: unknown[] = [], extraRequests: Record<string, unknown>[] = [], opts: { dependents?: Dependents; conflict?: Dependents; fastStart?: Record<string, Record<string, unknown>>; requestsOnly?: boolean; indexer?: Record<string, unknown>; search?: Record<string, unknown>; indexerTest?: Record<string, unknown> } = {}) {
  const calls: { method: string; path: string; url: string; body: Record<string, unknown> }[] = []
  let indexers = [{
    id: 'i1', name: 'Feed', kind: 'newznab', protocol: 'usenet', base_url: 'https://feed.example', api_path: '/api', api_key_set: true, secret_problem: null as string | null,
    categories: [2000], extra_query: '', priority: 25, enable_automatic_search: true, enable_interactive_search: true,
    minimum_seeders: 1, limit_period: 'day', search_pages: 3, cache_minutes: 60, query_limit: 100 as number | undefined, caps: null,
    status: {
      state: 'failing', paused_until: '2026-01-01T01:00:00Z' as string | null, grabs_paused_until: null, failures: 2, last_error: 'indexer: HTTP 503',
      last_failure_at: T, queries_used: 40, queries_free_at: T, grabs_used: 0, grabs_free_at: null,
    },
    created_at: T, updated_at: T,
    ...opts.indexer,
  }]
  const clients = [clientBase, ...extraClients.map((extra) => ({ ...clientBase, ...extra }))]
  let mappings: { id: string; host: string; remote_path: string; local_path: string; created_at: string; updated_at: string }[] = []
  let requests = [{
    id: 'r1', user_id: 'u2', requested_by: 'Alice', metadata_id: 'm1', title: 'The Movie', year: 2021, kind: 'movie', library_id: 'l1', profile_id: 'p1', season: null, episodes: [],
    state: 'pending', reason: null, grab_id: null as string | null, approved_by: null, searched_at: null, created_at: T, updated_at: T,
    job_id: null as string | null, episodes_total: null as number | null, episodes_covered: null as number | null,
  }]
  // `requestsOnly`: the extra requests in place of r1, each on r1's fields.
  const extras = extraRequests.map((extra) => ({ ...requests[0]!, ...extra }))
  requests = opts.requestsOnly ? extras : [...requests, ...extras]
  let blocked = [{ id: 'b1', release_title: 'Bad.Release', info_hash: null, protocol: 'usenet', indexer_id: 'i1', grab_id: 'g0', reason: 'CRC failed', created_at: T }]
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  const grab = (id: string, title: string, state: string, message: string | null) => ({
    id, client_id: 'c1', client_name: 'SAB', client_item_id: `nzo_${id}`, protocol: 'usenet', indexer_id: 'i1', release_title: title, guid: id,
    info_hash: null, size: 1_000_000_000, quality: 'webdl-1080p', quality_name: 'WEBDL-1080p', custom_formats: [], languages: [], target: null, state, message, created_at: T, updated_at: T,
  })
  let queue = [{
    ...grab('q1', 'Busy.Release', 'downloading', null),
    live: { status: 'downloading', total_bytes: 2_000_000_000, remaining_bytes: 500_000_000, eta_seconds: 3900, message: null, seeding: false },
    client_error: null,
  }]
  if (extraQueue.length) queue = [...queue, ...(extraQueue as typeof queue)]
  let defaults: { library_id: string; profile_id: string }[] = []
  let config = [{
    key: 'KOWNIP_ACQUISITION_REQUIRE_APPROVAL', type: 'enum', value: 'true', source: 'default', default: 'true', writable: true,
    restart_required: false, options: ['true', 'false'], description: 'Requests need approval',
  }]
  const release = (title: string, accepted: boolean, rank: number | null) => ({
    indexer_id: 'i1', indexer_name: 'Feed', protocol: 'usenet', title, guid: title, download_url: `https://feed.example/get/${title}`,
    magnet_url: null, info_url: null, published: T, age_minutes: 2880, size: 4_000_000_000, grabs: 3, seeders: null, peers: null,
    info_hash: null, categories: [2000], flags: [], quality: accepted ? 'webdl-1080p' : 'cam', score: 0, accepted, rank,
    rejections: accepted ? [] : [{ code: 'quality_not_allowed', text: 'CAM is not allowed in the profile.' }],
  })

  const fetcher = vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.split('?')[0]!
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) : {}
    calls.push({ method, path, url, body })
    if (path === '/api/v1/admin/qualities') return json(200, { items: [] })
    if (path === '/api/v1/admin/quality-profiles') return json(200, { items: [{ id: 'p1', name: 'HD', items: [], cutoff: 0, upgrade_allowed: false, formats: { min: 0, cutoff: 0, min_upgrade: 1 }, scores: [], created_at: T, updated_at: T }] })
    if (path === '/api/v1/admin/custom-formats') return json(200, { items: [] })
    if (path === '/api/v1/admin/indexers' && method === 'GET') return json(200, { items: indexers })
    if (path === '/api/v1/admin/indexers' && method === 'POST') {
      const made = { ...indexers[0]!, ...body, id: 'i2', api_key_set: !!body.api_key, status: { ...indexers[0]!.status, state: 'ok', failures: 0 } }
      indexers = [...indexers, made]
      return json(201, made)
    }
    if (path === '/api/v1/admin/indexers/i1' && method === 'PUT') {
      // A key sent with the save makes the stored one readable again.
      indexers = indexers.map((i) => (i.id === 'i1' ? { ...i, ...body, secret_problem: body.api_key ? null : i.secret_problem } : i))
      return json(200, indexers[0])
    }
    if (path === '/api/v1/admin/indexers/i1/resume') {
      indexers = indexers.map((i) => (i.id === 'i1' ? { ...i, status: { ...i.status, state: 'ok', failures: 0, paused_until: null } } : i))
      return json(200, indexers[0])
    }
    if (path === '/api/v1/admin/indexer-tests') return json(200, opts.indexerTest ?? { ok: true, caps: { server_title: 'Example', limit_max: 100, limit_default: 50, search: { available: true, params: ['q'] }, tv_search: { available: false, params: [] }, movie_search: { available: false, params: [] }, categories: [] } })
    if (path === '/api/v1/admin/download-clients' && method === 'POST') return json(201, { ...clients[0]!, ...body, id: 'c2' })
    if (path === '/api/v1/admin/download-clients') return json(200, { items: clients })
    if (path.startsWith('/api/v1/admin/download-clients/') && path.endsWith('/dependents')) return json(200, opts.dependents ?? NO_DEPENDENTS)
    if (path.startsWith('/api/v1/admin/download-clients/') && path.endsWith('/fast-start')) {
      const stats = opts.fastStart?.[path.split('/')[5]!]
      if (!stats) return json(404, { error: { code: 'not_found', message: 'no client' } })
      if (method === 'DELETE') {
        Object.assign(stats, { bytes_used: 0, entries: 0, full_entries: 0, ahead_entries: 0 })
        return new Response(null, { status: 204 })
      }
      return json(200, stats)
    }
    if (path.startsWith('/api/v1/admin/download-clients/') && (method === 'PUT' || method === 'DELETE') && opts.conflict && !url.includes('dependents=')) {
      return json(409, { error: { code: 'client_has_dependents', message: 'Library files stream from the download client.', details: opts.conflict } })
    }
    if (path.startsWith('/api/v1/admin/download-clients/') && method === 'DELETE') return new Response(null, { status: 204 })
    if (path.startsWith('/api/v1/admin/download-clients/') && method === 'PUT') {
      const saved = clients.find((c) => path.endsWith(`/${String(c.id)}`))
      // A password sent with the save makes the stored one readable again.
      if (saved && body.secret) saved.secret_problem = null
      return json(200, { ...saved, ...body })
    }
    if (path === '/api/v1/admin/download-clients/c1/items') return json(200, { items: [{ id: 'n1', title: 'Some.Download', category: 'kownip', status: 'downloading', total_bytes: 2_000_000_000, remaining_bytes: 1_000_000_000, eta_seconds: 60, output_path: null, local_path: null, message: null, seeding: false }] })
    if (path === '/api/v1/admin/remote-path-mappings' && method === 'GET') return json(200, { items: mappings })
    if (path === '/api/v1/admin/remote-path-mappings' && method === 'POST') {
      const made = { ...body, id: 'm1', created_at: T, updated_at: T }
      mappings = [...mappings, made]
      return json(201, made)
    }
    if (path === '/api/v1/admin/release-searches') {
      return json(200, {
        indexers_asked: 2, indexer_errors: [], releases: [release('The.Movie.2021.1080p.WEB-DL-GRP', true, 1), release('The.Movie.2021.CAM', false, null)],
        indexers_skipped: [{ indexer_id: 'i9', indexer_name: 'Other', reason: 'query_limit', message: 'the request limit set for the indexer is used up', until: null }],
        indexers_cached: body.refresh ? [] : [{ indexer_id: 'i1', indexer_name: 'Feed', fetched_at: T }],
        ...opts.search,
      })
    }
    if (path === '/api/v1/admin/grabs' && method === 'POST') return json(201, { id: 'g1', client_id: 'c1', client_name: 'SAB', client_item_id: 'n2', protocol: 'usenet', indexer_id: 'i1', release_title: body.title, guid: body.guid, info_hash: null, size: body.size, quality: body.quality, custom_formats: [], languages: [], target: null, state: 'grabbed', message: null, created_at: T, updated_at: T })
    if (path === '/api/v1/admin/grabs' && url.includes('request=r1')) {
      return json(200, { items: [{ ...grab('g4', 'First.Try', 'failed', 'CRC failed'), request_id: 'r1' }, { ...grab('q1', 'Busy.Release', 'downloading', null), request_id: 'r1', created_at: '2026-01-02T00:00:00Z' }], next_cursor: null })
    }
    if (path === '/api/v1/admin/grabs/g4' && method === 'GET') return json(200, { ...grab('g4', 'First.Try', 'failed', 'CRC failed'), request_id: 'r1' })
    if (path === '/api/v1/admin/grabs/g8' && method === 'GET') return json(200, { ...grab('g8', 'Lone.Release', 'imported', null), request_id: null })
    if (path === '/api/v1/admin/grabs') {
      const page = url.includes('cursor=c2')
        ? { items: [grab('g2', 'Older.Release', 'failed', 'CRC failed')], next_cursor: null }
        : { items: [grab('g1', 'Done.Release', 'imported', null)], next_cursor: 'c2' }
      return json(200, page)
    }
    if (path === '/api/v1/admin/download-queue') return json(200, { items: queue })
    if (path === '/api/v1/admin/grabs/q2/import' && method === 'POST') return new Response(null, { status: 202 })
    if (/^\/api\/v1\/admin\/grabs\/[^/]+\/(pause|resume)$/.test(path) && method === 'POST') return new Response(null, { status: 204 })
    if (path === '/api/v1/admin/grabs/q1' && method === 'DELETE') { queue = []; return new Response(null, { status: 204 }) }
    if (path === '/api/v1/libraries') return json(200, { items: [{ id: 'l1', name: 'Films' }] })
    if (path === '/api/v1/admin/library-profiles') return json(200, { items: defaults })
    if (path === '/api/v1/admin/libraries/l1/quality-profile' && method === 'PUT') {
      defaults = [{ library_id: 'l1', profile_id: String(body.profile_id) }]
      return json(200, { profile_id: body.profile_id })
    }
    if (path === '/api/v1/admin/config' && method === 'GET') return json(200, { items: config })
    if (path === '/api/v1/admin/config' && method === 'PATCH') {
      config = config.map((c) => (c.key in body ? { ...c, value: body[c.key] } : c))
      return json(200, { items: config })
    }
    if (path === '/api/v1/admin/blocklist') return json(200, { items: blocked })
    if (path === '/api/v1/admin/blocklist/b1') { blocked = []; return new Response(null, { status: 204 }) }
    // moss filters by `state` (a comma list) and caps the page at `limit`; `total` counts the whole filter. Pending
    // alone is the oldest first, every other list the newest change first.
    if (path === '/api/v1/requests') {
      const query = new URL(url, 'http://moss').searchParams
      const states = query.get('state')?.split(',')
      const limit = Number(query.get('limit') ?? Infinity)
      const oldest = states?.length === 1 && states[0] === 'pending'
      const matching = requests
        .filter((r) => !states || states.includes(r.state))
        .sort((a, b) => (oldest ? a.created_at.localeCompare(b.created_at) : b.updated_at.localeCompare(a.updated_at)))
      return json(200, { items: matching.slice(0, limit), total: matching.length })
    }
    const one = path.match(/^\/api\/v1\/requests\/([^/]+)$/)
    if (one && method === 'GET') {
      const found = requests.find((r) => r.id === one[1])
      return found ? json(200, found) : json(404, { error: { code: 'not_found', message: 'no request' } })
    }
    const act = path.match(/^\/api\/v1\/admin\/requests\/([^/]+)\/(approve|decline|search)$/)
    if (act && method === 'POST') {
      const [, rid, action] = act
      const next = action === 'approve' ? { state: 'grabbed', grab_id: 'g9' } : action === 'decline' ? { state: 'declined', reason: body.reason ?? null } : {}
      requests = requests.map((r) => (r.id === rid ? { ...r, ...next } : r))
      return json(200, requests.find((r) => r.id === rid))
    }
    return json(404, { error: { code: 'not_found', message: `no route ${method} ${path}` } })
  })
  return { fetcher, calls }
}

let server: ReturnType<typeof fakeServer>
beforeEach(() => {
  localStorage.clear()
  server = fakeServer()
  vi.stubGlobal('fetch', server.fetcher)
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function renderPage(path: string) {
  const client = acquisitionClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[adminPath(path)]}>
          <PagesMount />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

const sent = (method: string, path: string) => server.calls.filter((c) => c.method === method && c.path === path)

test('lists the indexers, tests a new one and adds it', async () => {
  renderPage('/download/indexers')
  const list = await screen.findByRole('list', { name: 'Indexers' })
  expect(within(list).getByRole('button', { name: 'Edit Feed' })).toBeTruthy()
  fireEvent.click(within(list).getByRole('button', { name: /Add indexer/ }))
  const form = await screen.findByRole('form', { name: 'Add indexer' })
  const panel = within(screen.getByRole('dialog', { name: 'Add indexer' }))
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Second' } })
  fireEvent.change(within(form).getByLabelText('URL'), { target: { value: 'https://second.example' } })
  fireEvent.change(within(form).getByLabelText('API key'), { target: { value: 'k3y' } })
  fireEvent.click(panel.getByRole('button', { name: 'Test' }))
  expect(await panel.findByText(/The indexer answered\. Example\./)).toBeTruthy()
  expect(sent('POST', '/api/v1/admin/indexer-tests')[0]!.body).toMatchObject({ name: 'Second', base_url: 'https://second.example', api_key: 'k3y' })
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/indexers')).toHaveLength(1))
  expect(sent('POST', '/api/v1/admin/indexers')[0]!.body).toMatchObject({ name: 'Second', kind: 'newznab', categories: [], priority: 25 })
  expect(await screen.findByRole('button', { name: 'Edit Second' })).toBeTruthy()
})

test('an indexer with an unreadable key shows a warning on its card and in its form', async () => {
  server = fakeServer([], [], [], { indexer: { secret_problem: 'secret_unreadable' } })
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download/indexers')
  const list = await screen.findByRole('list', { name: 'Indexers' })
  // One warning on the card, as its status line, with the warning dot.
  expect(within(list).getAllByText("The saved key can't be read. Enter it again.")).toHaveLength(1)
  expect(list.querySelector('.settings-card-dot')).toHaveAttribute('data-dot', 'warning')
  fireEvent.click(within(list).getByRole('button', { name: 'Edit Feed' }))
  const form = await screen.findByRole('form', { name: 'Edit Feed' })
  expect(within(form).getByText("The saved key can't be read. Enter it again.")).toBeTruthy()
  // Saving a new key clears it: moss answers `secret_problem: null` on the next read.
  fireEvent.change(within(form).getByLabelText('API key'), { target: { value: 'fresh' } })
  fireEvent.click(within(screen.getByRole('dialog', { name: 'Edit Feed' })).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(screen.queryByRole('form', { name: 'Edit Feed' })).toBeNull())
  await waitFor(() => expect(screen.queryByText("The saved key can't be read. Enter it again.")).toBeNull())
})

test('a client with an unreadable password shows a warning on its card and in its form', async () => {
  server = fakeServer([{ id: 'c9', name: 'Locked', secret_problem: 'secret_unreadable' }])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  const text = "The saved password or key can't be read. Enter it again."
  expect(within(list).getAllByText(text)).toHaveLength(1)
  expect(within(list).getByText(text).closest('li')!.querySelector('.settings-card-dot')).toHaveAttribute('data-dot', 'warning')
  fireEvent.click(within(list).getByRole('button', { name: 'Edit Locked' }))
  const form = await screen.findByRole('form', { name: 'Edit Locked' })
  expect(within(form).getByText(text)).toBeTruthy()
  fireEvent.change(within(form).getByLabelText('API key'), { target: { value: 'fresh' } })
  fireEvent.click(within(screen.getByRole('dialog', { name: 'Edit Locked' })).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(screen.queryByRole('form', { name: 'Edit Locked' })).toBeNull())
  await waitFor(() => expect(screen.queryByText(text)).toBeNull())
})

test('a refused address shows a plain message in the indexer test and in a search', async () => {
  server = fakeServer([], [], [], {
    indexerTest: { ok: false, caps: null, error: { code: 'address_refused', message: 'refused 10.0.0.5' } },
    search: {
      indexer_errors: [{ indexer_id: 'i1', indexer_name: 'Feed', code: 'address_refused', message: 'refused 10.0.0.5' }],
      indexers_skipped: [{ indexer_id: 'i2', indexer_name: 'Locked', reason: 'secret_unreadable', message: 'raw', until: null }],
    },
  })
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download/indexers')
  fireEvent.click(await screen.findByRole('button', { name: 'Edit Feed' }))
  const panel = within(await screen.findByRole('dialog', { name: 'Edit Feed' }))
  fireEvent.click(panel.getByRole('button', { name: 'Test' }))
  expect(await panel.findByText('The test failed. kownip refused this address because it is on your own network or a reserved range.')).toBeTruthy()
  expect(panel.queryByText(/10\.0\.0\.5/)).toBeNull()
  cleanup()
  renderPage('/releases')
  const form = await screen.findByRole('form', { name: 'Search for releases' })
  fireEvent.change(within(form).getByLabelText('Title'), { target: { value: 'The Movie' } })
  fireEvent.change(within(form).getByLabelText('Year'), { target: { value: '2021' } })
  await waitFor(() => expect((within(form).getByRole('button', { name: 'Search' }) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(within(form).getByRole('button', { name: 'Search' }))
  expect(await screen.findByText(/Feed: This indexer's address now points to your own network, so kownip stopped using it\. Open the indexer and test it/)).toBeTruthy()
  expect(screen.getByText(/Locked was not asked: The saved key can't be read\. Enter it again\./)).toBeTruthy()
})

test('shows a paused indexer, resumes it, and saves its limits', async () => {
  renderPage('/download/indexers')
  const list = await screen.findByRole('list', { name: 'Indexers' })
  expect(within(list).getByText(/Paused until .* after 2 failures/)).toBeTruthy()
  expect(within(list).getByText('indexer: HTTP 503')).toBeTruthy()
  expect(within(list).getByText('40 of 100 requests this day')).toBeTruthy()
  fireEvent.click(within(list).getByRole('button', { name: 'Resume Feed' }))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/indexers/i1/resume')).toHaveLength(1))
  await waitFor(() => expect(within(list).queryByRole('button', { name: 'Resume Feed' })).toBeNull())

  fireEvent.click(within(list).getByRole('button', { name: /Add indexer/ }))
  const form = await screen.findByRole('form', { name: 'Add indexer' })
  const panel = within(screen.getByRole('dialog', { name: 'Add indexer' }))
  fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'Slug' } })
  fireEvent.change(within(form).getByLabelText('URL'), { target: { value: 'https://slug.example' } })
  fireEvent.click(panel.getByRole('button', { name: 'Show limits' }))
  fireEvent.change(within(form).getByLabelText('Requests'), { target: { value: '50' } })
  fireEvent.change(within(form).getByLabelText('Grabs'), { target: { value: '5' } })
  fireEvent.change(within(form).getByLabelText('Per'), { target: { value: 'hour' } })
  fireEvent.change(within(form).getByLabelText('Result pages'), { target: { value: '1' } })
  fireEvent.change(within(form).getByLabelText('Keep results for'), { target: { value: '120' } })
  await waitFor(() => expect(within(form).getByRole('option', { name: 'SAB' })).toBeTruthy())
  fireEvent.change(within(form).getByLabelText('Download client'), { target: { value: 'c1' } })
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/indexers')).toHaveLength(1))
  expect(sent('POST', '/api/v1/admin/indexers')[0]!.body).toMatchObject({
    query_limit: 50, grab_limit: 5, limit_period: 'hour', search_pages: 1, cache_minutes: 120, download_client_id: 'c1',
  })
})

test('shows a client, its queue, and adds a path mapping', async () => {
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  expect(within(list).getByText('sab.lan:8080')).toBeTruthy()
  fireEvent.click(within(list).getByRole('button', { name: 'Queue of SAB' }))
  expect(await screen.findByText('Some.Download')).toBeTruthy()
  expect(screen.getByText(/downloading · 2.0 GB · 1.0 GB left/)).toBeTruthy()

  const form = screen.getByRole('form', { name: 'Add a mapping' })
  fireEvent.change(within(form).getByLabelText('Host'), { target: { value: 'sab.lan' } })
  fireEvent.change(within(form).getByLabelText('Remote path'), { target: { value: '/downloads' } })
  fireEvent.change(within(form).getByLabelText('Local path'), { target: { value: '/mnt/dl' } })
  fireEvent.click(within(form).getByRole('button', { name: 'Add' }))
  expect(await screen.findByText(/\/downloads → \/mnt\/dl/)).toBeTruthy()
  expect(sent('POST', '/api/v1/admin/remote-path-mappings')[0]!.body).toEqual({ host: 'sab.lan', remote_path: '/downloads', local_path: '/mnt/dl' })
})

test('selects an engine, edits its settings, and keeps a custom name when changing engines', async () => {
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  fireEvent.click(within(list).getByRole('button', { name: /Add download client/ }))
  const form = within(await screen.findByRole('form', { name: 'Add Download Client' }))
  const panel = within(screen.getByRole('dialog', { name: 'Add Download Client' }))
  const button = (name: string) => panel.getByRole('button', { name })
  const tabs = () => within(form.getByRole('tablist', { name: 'Sections' }))
  const shown = () => within(form.getByRole('tabpanel'))
  const engine = (name: string) => within(form.getByRole('radiogroup', { name: 'Engine' })).getByRole('radio', { name })

  expect(form.getByRole('radio', { name: 'Torrent' })).toHaveProperty('checked', true)
  expect(within(form.getByRole('group', { name: 'Native' })).getByRole('radio', { name: 'Torrent DAV' })).toBeTruthy()
  expect(within(form.getByRole('group', { name: 'External Torrent Engines' })).getByRole('radio', { name: 'qBittorrent' })).toBeTruthy()
  expect(engine('Torrent Engine')).toHaveProperty('checked', true)
  const torrentEngineDetails = form.getByRole('region', { name: 'kownip Torrent Engine' })
  expect(within(torrentEngineDetails).getByText(/^The kownip server downloads the full torrent from peers/)).toBeTruthy()
  const torrentEngineTitle = within(torrentEngineDetails).getByRole('heading', { name: 'kownip Torrent Engine' })
  expect(torrentEngineTitle.querySelector('svg.acq-pick-wordmark')).toHaveAttribute('aria-hidden', 'true')
  expect(torrentEngineDetails.querySelector('[data-native="engine"] .acq-native-mark')).toBeTruthy()
  expect(form.queryByRole('tablist')).toBeNull()
  expect(form.getByRole('link', { name: 'librqbit' })).toHaveProperty('href', 'https://github.com/ikatson/rqbit')
  expect(form.queryByRole('heading', { name: 'What stays on disk' })).toBeNull()
  fireEvent.click(engine('Torrent DAV'))
  const torrentDavDetails = form.getByRole('region', { name: 'kownip Torrent DAV' })
  expect(within(torrentDavDetails).getByText(/^The kownip server adds a stream link/)).toBeTruthy()
  expect(torrentDavDetails.querySelector('[data-native="dav"] .acq-native-mark')).toBeTruthy()
  expect(form.getByRole('link', { name: 'librqbit' })).toHaveProperty('href', 'https://github.com/ikatson/rqbit')
  expect(form.getByRole('heading', { name: 'What stays on disk' })).toBeTruthy()
  expect(form.getByText(/saves the \.torrent metadata/)).toBeTruthy()
  fireEvent.click(engine('Torrent Engine'))
  expect(panel.queryByRole('button', { name: 'Save' })).toBeNull()
  fireEvent.click(button('Next'))
  expect(form.getByLabelText('Name')).toHaveProperty('value', 'Torrent Engine')
  expect(form.getByLabelText('Name')).toHaveProperty('placeholder', 'Torrent Engine')
  expect(tabs().queryByRole('tab', { name: 'Connection' })).toBeNull()
  expect(shown().getByRole('switch', { name: /Enabled/ })).toBeTruthy()

  fireEvent.click(button('Change engine'))
  expect(document.activeElement).toBe(engine('Torrent Engine'))
  fireEvent.click(engine('qBittorrent'))
  const details = form.getByRole('region', { name: 'qBittorrent' })
  expect(details).toHaveProperty('tabIndex', 0)
  expect(within(details).getByRole('heading', { name: 'Search and RSS' })).toBeTruthy()
  expect(within(details).getByText('Torrent · External Installation')).toBeTruthy()
  expect(within(details).getByText('Install and run qBittorrent yourself.')).toBeTruthy()
  expect(within(details).getByText('Enable the Web UI in qBittorrent.')).toBeTruthy()
  const homepage = within(details).getByRole('link', { name: 'Open the qBittorrent website' })
  expect(homepage).toHaveProperty('href', 'https://www.qbittorrent.org/')
  expect(within(homepage).getByRole('heading', { name: 'qBittorrent' })).toBeTruthy()
  expect(homepage.querySelector('img')).toBeTruthy()
  fireEvent.click(button('Next'))
  expect(document.activeElement).toBe(form.getByRole('heading', { name: 'Engine' }))
  expect(form.getByLabelText('Name')).toHaveProperty('value', 'qBittorrent')
  expect(shown().getByLabelText('Host')).toBeTruthy()
  fireEvent.click(tabs().getByRole('tab', { name: 'Cleanup' }))
  expect(shown().getByRole('switch', { name: 'Remove failed downloads' })).toBeTruthy()
  expect(shown().queryByLabelText('Host')).toBeNull()
  fireEvent.change(form.getByLabelText('Name'), { target: { value: 'Stream' } })

  fireEvent.click(button('Change engine'))
  fireEvent.click(form.getByRole('radio', { name: 'Usenet' }))
  expect(engine('Usenet Engine')).toHaveProperty('checked', true)
  expect(form.getByText(/^The kownip server reads the \.nzb and downloads the full release/)).toBeTruthy()
  expect(form.getByRole('link', { name: 'InfiniDysk' })).toHaveProperty('href', 'https://github.com/infinidysk/infinidysk')
  expect(form.queryByRole('heading', { name: 'What stays on disk' })).toBeNull()
  fireEvent.click(within(form.getByRole('group', { name: 'External Usenet Engines' })).getByRole('radio', { name: 'SABnzbd' }))
  expect(form.getByRole('heading', { name: '16 languages' })).toBeTruthy()
  expect(form.getByText('Install and run SABnzbd yourself.')).toBeTruthy()
  expect(form.getByText('Copy the API key from Config → General.')).toBeTruthy()
  fireEvent.click(engine('Usenet blackhole'))
  expect(form.getByText('Install and run a separate download client that supports a watch folder.')).toBeTruthy()
  fireEvent.click(engine('Usenet DAV'))
  expect(form.getByRole('heading', { name: 'kownip Usenet DAV' })).toBeTruthy()
  expect(form.getByText(/^The kownip server reads the \.nzb and checks the file layout/)).toBeTruthy()
  expect(form.getByRole('link', { name: 'InfiniDysk' })).toHaveProperty('href', 'https://github.com/infinidysk/infinidysk')
  expect(form.getByRole('heading', { name: 'What stays on disk' })).toBeTruthy()
  expect(form.getByText(/saves the \.nzb/)).toBeTruthy()
  fireEvent.click(button('Next'))
  expect(form.getByLabelText('Name')).toHaveProperty('value', 'Stream')
  expect(form.getByLabelText('Name')).toHaveProperty('placeholder', 'Usenet DAV')
  expect(tabs().getByRole('tab', { name: 'Connection' })).toHaveProperty('ariaSelected', 'true')
  expect(shown().getByLabelText('Host')).toBeTruthy()
  fireEvent.click(button('Save'))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/download-clients')).toHaveLength(1))
  expect(sent('POST', '/api/v1/admin/download-clients')[0]!.body).toMatchObject({ name: 'Stream', kind: 'usenet', on_demand: true })
})

test('saves a new client with the default engine name', async () => {
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  fireEvent.click(within(list).getByRole('button', { name: /Add download client/ }))
  const panel = within(await screen.findByRole('dialog', { name: 'Add Download Client' }))
  fireEvent.click(panel.getByRole('button', { name: 'Next' }))
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/download-clients')).toHaveLength(1))
  expect(sent('POST', '/api/v1/admin/download-clients')[0]!.body).toMatchObject({ name: 'Torrent Engine', kind: 'torrent', on_demand: false })
})

test('the Connections field is sent for a Usenet engine only', async () => {
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  const add = async () => {
    fireEvent.click(within(list).getByRole('button', { name: /Add download client/ }))
    const dialog = await screen.findByRole('dialog', { name: 'Add Download Client' })
    return { panel: within(dialog), form: within(within(dialog).getByRole('form', { name: 'Add Download Client' })) }
  }
  const posted = () => sent('POST', '/api/v1/admin/download-clients')

  // The Usenet Engine sends it.
  let { panel, form } = await add()
  fireEvent.click(form.getByRole('radio', { name: 'Usenet' }))
  fireEvent.click(panel.getByRole('button', { name: 'Next' }))
  const field = form.getByLabelText('Connections')
  expect(field).toHaveProperty('placeholder', '8')
  expect(field).toHaveAttribute('min', '1')
  expect(field).toHaveAttribute('max', '100')
  expect(form.getByText("Match your provider's plan.")).toBeTruthy()
  fireEvent.change(field, { target: { value: '20' } })
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(1))
  expect(posted()[0]!.body).toMatchObject({ kind: 'usenet', on_demand: false, connections: 20 })

  // Usenet DAV (the on-demand engine) sends it too.
  ;({ panel, form } = await add())
  fireEvent.click(form.getByRole('radio', { name: 'Usenet' }))
  fireEvent.click(form.getByRole('radio', { name: 'Usenet DAV' }))
  fireEvent.click(panel.getByRole('button', { name: 'Next' }))
  fireEvent.change(form.getByLabelText('Connections'), { target: { value: '30' } })
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(2))
  expect(posted()[1]!.body).toMatchObject({ kind: 'usenet', on_demand: true, connections: 30 })

  // Other kinds show no field and send none.
  for (const [protocol, name] of [['Usenet', 'SABnzbd'], ['Torrent', 'Torrent Engine'], ['Torrent', 'qBittorrent']] as const) {
    const count = posted().length
    ;({ panel, form } = await add())
    fireEvent.click(form.getByRole('radio', { name: protocol }))
    fireEvent.click(form.getByRole('radio', { name }))
    fireEvent.click(panel.getByRole('button', { name: 'Next' }))
    expect(form.queryByLabelText('Connections')).toBeNull()
    if (name !== 'Torrent Engine') fireEvent.change(form.getByLabelText('Host'), { target: { value: 'dl.lan' } })
    fireEvent.click(panel.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(posted()).toHaveLength(count + 1))
    expect(posted()[count]!.body).not.toHaveProperty('connections')
  }
})

test('editing a Usenet client loads its saved connections', async () => {
  server = fakeServer([{ id: 'c3', name: 'News', kind: 'usenet', host: 'news.example', port: 563, use_tls: true, connections: 12 }])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  fireEvent.click(within(list).getByRole('button', { name: 'Edit News' }))
  const dialog = within(await screen.findByRole('dialog', { name: 'Edit News' }))
  expect(dialog.getByLabelText('Connections')).toHaveProperty('value', '12')
  fireEvent.change(dialog.getByLabelText('Connections'), { target: { value: '40' } })
  fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(sent('PUT', '/api/v1/admin/download-clients/c3')).toHaveLength(1))
  expect(sent('PUT', '/api/v1/admin/download-clients/c3')[0]!.body).toMatchObject({ kind: 'usenet', connections: 40 })
})

test('Article check: a new Usenet client defaults to every article and sends sample when chosen; other kinds send none', async () => {
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  const add = async (protocol: string, name?: string) => {
    fireEvent.click(within(list).getByRole('button', { name: /Add download client/ }))
    const dialog = await screen.findByRole('dialog', { name: 'Add Download Client' })
    const form = within(within(dialog).getByRole('form', { name: 'Add Download Client' }))
    fireEvent.click(form.getByRole('radio', { name: protocol }))
    if (name) fireEvent.click(form.getByRole('radio', { name }))
    fireEvent.click(within(dialog).getByRole('button', { name: 'Next' }))
    return { panel: within(dialog), form }
  }
  const posted = () => sent('POST', '/api/v1/admin/download-clients')

  let { panel, form } = await add('Usenet')
  const field = form.getByLabelText('Article check')
  expect(field).toHaveProperty('value', 'full')
  expect(within(field).getAllByRole('option').map((o) => o.textContent)).toEqual(['Every article', 'A sample (5 %)'])
  expect(form.getByText(/check that its articles exist on the server/)).toBeTruthy()
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(1))
  expect(posted()[0]!.body).toMatchObject({ kind: 'usenet', verify: 'full' })

  ;({ panel, form } = await add('Usenet'))
  fireEvent.change(form.getByLabelText('Article check'), { target: { value: 'sample' } })
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(2))
  expect(posted()[1]!.body).toMatchObject({ kind: 'usenet', verify: 'sample' })

  ;({ panel, form } = await add('Torrent', 'Torrent Engine'))
  expect(form.queryByLabelText('Article check')).toBeNull()
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(3))
  expect(posted()[2]!.body).not.toHaveProperty('verify')
})

test('Article check: editing shows the saved value; a client saved before the setting shows every article', async () => {
  server = fakeServer([
    { id: 'c3', name: 'News', kind: 'usenet', host: 'news.example', port: 563, use_tls: true, verify: 'sample' },
    { id: 'c4', name: 'Old', kind: 'usenet', host: 'old.example', port: 563, use_tls: true, verify: null },
  ])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  fireEvent.click(within(list).getByRole('button', { name: 'Edit News' }))
  let dialog = within(await screen.findByRole('dialog', { name: 'Edit News' }))
  expect(dialog.getByLabelText('Article check')).toHaveProperty('value', 'sample')
  fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(sent('PUT', '/api/v1/admin/download-clients/c3')).toHaveLength(1))
  expect(sent('PUT', '/api/v1/admin/download-clients/c3')[0]!.body).toMatchObject({ verify: 'sample' })

  fireEvent.click(within(list).getByRole('button', { name: 'Edit Old' }))
  dialog = within(await screen.findByRole('dialog', { name: 'Edit Old' }))
  expect(dialog.getByLabelText('Article check')).toHaveProperty('value', 'full')
})

test('health settings: a new Usenet client sends the defaults, then the chosen values; other kinds send none', async () => {
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  const add = async (protocol: string, name?: string) => {
    fireEvent.click(within(list).getByRole('button', { name: /Add download client/ }))
    const dialog = await screen.findByRole('dialog', { name: 'Add Download Client' })
    const form = within(within(dialog).getByRole('form', { name: 'Add Download Client' }))
    fireEvent.click(form.getByRole('radio', { name: protocol }))
    if (name) fireEvent.click(form.getByRole('radio', { name }))
    fireEvent.click(within(dialog).getByRole('button', { name: 'Next' }))
    return { panel: within(dialog), form }
  }
  const posted = () => sent('POST', '/api/v1/admin/download-clients')

  let { panel, form } = await add('Usenet')
  const broken = form.getByLabelText('When a file is broken')
  expect(broken).toHaveProperty('value', 'research')
  expect(within(broken).getAllByRole('option').map((o) => o.textContent)).toEqual(['Search for another release', 'Remove the file', 'Do nothing'])
  const par2 = form.getByLabelText('PAR2 repair')
  expect(par2).toHaveProperty('value', 'on')
  expect(within(par2).getAllByRole('option').map((o) => o.textContent)).toEqual(['On', 'Off'])
  expect(form.getByText(/This happens when a missing article is found twice/)).toBeTruthy()
  expect(form.getByText(/This reads the whole release once/)).toBeTruthy()
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(1))
  expect(posted()[0]!.body).toMatchObject({ kind: 'usenet', on_unhealthy: 'research', repair: 'on' })

  ;({ panel, form } = await add('Usenet'))
  fireEvent.change(form.getByLabelText('When a file is broken'), { target: { value: 'nothing' } })
  fireEvent.change(form.getByLabelText('PAR2 repair'), { target: { value: 'off' } })
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(2))
  expect(posted()[1]!.body).toMatchObject({ kind: 'usenet', on_unhealthy: 'nothing', repair: 'off' })

  ;({ panel, form } = await add('Torrent', 'Torrent Engine'))
  expect(form.queryByLabelText('When a file is broken')).toBeNull()
  expect(form.queryByLabelText('PAR2 repair')).toBeNull()
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(3))
  expect(posted()[2]!.body).not.toHaveProperty('on_unhealthy')
  expect(posted()[2]!.body).not.toHaveProperty('repair')
})

test('health settings: editing shows the saved values; a client saved before the settings shows the defaults', async () => {
  server = fakeServer([
    { id: 'c3', name: 'News', kind: 'usenet', host: 'news.example', port: 563, use_tls: true, on_unhealthy: 'remove', repair: 'off' },
    { id: 'c4', name: 'Old', kind: 'usenet', host: 'old.example', port: 563, use_tls: true },
  ])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  fireEvent.click(within(list).getByRole('button', { name: 'Edit News' }))
  let dialog = within(await screen.findByRole('dialog', { name: 'Edit News' }))
  expect(dialog.getByLabelText('When a file is broken')).toHaveProperty('value', 'remove')
  expect(dialog.getByLabelText('PAR2 repair')).toHaveProperty('value', 'off')
  fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(sent('PUT', '/api/v1/admin/download-clients/c3')).toHaveLength(1))
  expect(sent('PUT', '/api/v1/admin/download-clients/c3')[0]!.body).toMatchObject({ on_unhealthy: 'remove', repair: 'off' })

  fireEvent.click(within(list).getByRole('button', { name: 'Edit Old' }))
  dialog = within(await screen.findByRole('dialog', { name: 'Edit Old' }))
  expect(dialog.getByLabelText('When a file is broken')).toHaveProperty('value', 'research')
  expect(dialog.getByLabelText('PAR2 repair')).toHaveProperty('value', 'on')
})

describe('fast start', () => {
  const usenet = { kind: 'usenet', host: 'news.example', port: 563, use_tls: true, connections: 12 }
  const saved = {
    ...usenet, id: 'c3', name: 'News', fast_start: true, fast_start_bytes: 30e9, fast_start_head_bytes: 8 * 1048576, fast_start_tail_bytes: 4 * 1048576,
    fast_start_max_age_days: 14, prefetch_continue: true, prefetch_next_episode: false, prefetch_hover: false, prefetch_title_open: true,
    prefetch_connections: 3, prefetch_hover_dwell_ms: 700, prefetch_per_minute: 20, idle_connections: 1,
  }
  const stats = () => ({ enabled: true, bytes_used: 12.4e9, bytes_limit: 20e9, entries: 352, full_entries: 300, ahead_entries: 40, ceiling_bytes: 80e9, running: true, reads: 0, hits: 0 })
  const edit = async (name: string) => {
    const list = await screen.findByRole('list', { name: 'Download Clients' })
    fireEvent.click(within(list).getByRole('button', { name: `Edit ${name}` }))
    const dialog = within(await screen.findByRole('dialog', { name: `Edit ${name}` }))
    fireEvent.click(dialog.getByRole('tab', { name: 'Fast start' }))
    return dialog
  }
  const put = () => sent('PUT', '/api/v1/admin/download-clients/c3')

  test('editing shows the saved values and sends them back', async () => {
    server = fakeServer([saved], [], [], { fastStart: { c3: stats() } })
    vi.stubGlobal('fetch', server.fetcher)
    renderPage('/download/clients')
    const dialog = await edit('News')
    expect(dialog.getByLabelText('Store size')).toHaveProperty('value', '30')
    expect(dialog.getByLabelText('Remove files not played for')).toHaveProperty('value', '14')
    expect(dialog.getByRole('switch', { name: 'Download ahead the next episode' }).getAttribute('aria-checked')).toBe('false')
    expect(dialog.getByLabelText('Download ahead connections')).toHaveProperty('value', '3')
    expect(dialog.getByLabelText('Connections kept open')).toHaveProperty('value', '1')
    expect(dialog.getByLabelText('Head size')).toHaveProperty('value', '8')
    expect(dialog.getByText('Below 16 MB, players may reach Usenet when opening a file.')).toBeTruthy()

    fireEvent.change(dialog.getByLabelText('Remove files not played for'), { target: { value: '30' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(put()).toHaveLength(1))
    expect(put()[0]!.body).toMatchObject({
      fast_start: true, fast_start_bytes: 30e9, fast_start_head_bytes: 8 * 1048576, fast_start_tail_bytes: 4 * 1048576, fast_start_max_age_days: 30,
      prefetch_continue: true, prefetch_next_episode: false, prefetch_hover: false, prefetch_title_open: true, prefetch_connections: 3,
      prefetch_hover_dwell_ms: 700, prefetch_per_minute: 20, idle_connections: 1,
    })
  })

  test('off greys out the rest and still sends the values', async () => {
    server = fakeServer([saved], [], [], { fastStart: { c3: stats() } })
    vi.stubGlobal('fetch', server.fetcher)
    renderPage('/download/clients')
    const dialog = await edit('News')
    fireEvent.click(dialog.getByRole('switch', { name: 'Fast start' }))
    expect(dialog.getByLabelText('Store size')).toHaveProperty('disabled', true)
    expect(dialog.getByLabelText('Download ahead connections')).toHaveProperty('disabled', true)
    expect(dialog.getByRole('switch', { name: 'Download ahead Continue Watching' })).toHaveProperty('disabled', true)
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(put()).toHaveLength(1))
    expect(put()[0]!.body).toMatchObject({ fast_start: false, fast_start_bytes: 30e9, prefetch_connections: 3, idle_connections: 1 })
  })

  test('a new Usenet client sends the defaults and leaves the connection counts to moss; other kinds send none', async () => {
    renderPage('/download/clients')
    const list = await screen.findByRole('list', { name: 'Download Clients' })
    const add = async (protocol: string, name?: string) => {
      fireEvent.click(within(list).getByRole('button', { name: /Add download client/ }))
      const dialog = await screen.findByRole('dialog', { name: 'Add Download Client' })
      const form = within(within(dialog).getByRole('form', { name: 'Add Download Client' }))
      fireEvent.click(form.getByRole('radio', { name: protocol }))
      if (name) fireEvent.click(form.getByRole('radio', { name }))
      fireEvent.click(within(dialog).getByRole('button', { name: 'Next' }))
      return { panel: within(dialog), form }
    }
    const posted = () => sent('POST', '/api/v1/admin/download-clients')
    let { panel } = await add('Usenet')
    expect(panel.queryByText('Clear')).toBeNull()
    fireEvent.click(panel.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(posted()).toHaveLength(1))
    expect(posted()[0]!.body).toMatchObject({ fast_start: true, fast_start_bytes: 20e9, fast_start_head_bytes: 32 * 1048576, fast_start_tail_bytes: 2 * 1048576, fast_start_max_age_days: 0 })
    expect(posted()[0]!.body).not.toHaveProperty('prefetch_connections')
    expect(posted()[0]!.body).not.toHaveProperty('idle_connections')

    ;({ panel } = await add('Torrent', 'Torrent Engine'))
    expect(panel.queryByRole('tab', { name: 'Fast start' })).toBeNull()
    fireEvent.click(panel.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(posted()).toHaveLength(2))
    expect(posted()[1]!.body).not.toHaveProperty('fast_start')
  })

  test('Advanced is hidden until opened', async () => {
    server = fakeServer([saved], [], [], { fastStart: { c3: stats() } })
    vi.stubGlobal('fetch', server.fetcher)
    renderPage('/download/clients')
    const dialog = await edit('News')
    const toggle = dialog.getByRole('button', { name: 'Show advanced' })
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    expect(dialog.getByLabelText('Head size').closest('[inert]')).not.toBeNull()
    fireEvent.click(toggle)
    expect(dialog.getByRole('button', { name: 'Hide advanced' }).getAttribute('aria-expanded')).toBe('true')
    expect(dialog.getByLabelText('Head size').closest('[inert]')).toBeNull()
    expect(dialog.getByLabelText('Pointer rest time')).toHaveProperty('value', '700')
  })

  test('the split line follows the counts, and counts moss refuses show an error and stop the save', async () => {
    server = fakeServer([{ ...saved, prefetch_connections: null, idle_connections: null }], [], [], { fastStart: { c3: stats() } })
    vi.stubGlobal('fetch', server.fetcher)
    renderPage('/download/clients')
    const dialog = await edit('News')
    expect(dialog.getByText('12 total: up to 2 for download ahead, 2 kept open')).toBeTruthy()
    fireEvent.change(dialog.getByLabelText('Download ahead connections'), { target: { value: '4' } })
    expect(dialog.getByText('12 total: up to 4 for download ahead, 2 kept open')).toBeTruthy()

    fireEvent.change(dialog.getByLabelText('Download ahead connections'), { target: { value: '12' } })
    fireEvent.change(dialog.getByLabelText('Connections kept open'), { target: { value: '13' } })
    expect(dialog.getByText('Use fewer than the 12 connections.')).toBeTruthy()
    expect(dialog.getByText('Use no more than the 12 connections.')).toBeTruthy()
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    expect(dialog.getByRole('tab', { name: 'Fast start, has an error' })).toBeTruthy()
    expect(put()).toHaveLength(0)

    // moss also caps both at 8.
    fireEvent.change(dialog.getByLabelText('Download ahead connections'), { target: { value: '9' } })
    fireEvent.change(dialog.getByLabelText('Connections kept open'), { target: { value: '9' } })
    expect(dialog.getByText('Use 1 to 8.')).toBeTruthy()
    expect(dialog.getByText('Use 0 to 8.')).toBeTruthy()

    fireEvent.change(dialog.getByLabelText('Download ahead connections'), { target: { value: '8' } })
    fireEvent.change(dialog.getByLabelText('Connections kept open'), { target: { value: '8' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(put()).toHaveLength(1))
    expect(put()[0]!.body).toMatchObject({ prefetch_connections: 8, idle_connections: 8 })
  })

  test('the usage line shows the store, and Clear confirms, deletes it and reads it again', async () => {
    server = fakeServer([saved], [], [], { fastStart: { c3: stats() } })
    vi.stubGlobal('fetch', server.fetcher)
    renderPage('/download/clients')
    const dialog = await edit('News')
    expect(await dialog.findByText('12.4 GB of 20 GB · 352 files (40 filled ahead)')).toBeTruthy()
    const reads = sent('GET', '/api/v1/admin/download-clients/c3/fast-start').length
    fireEvent.click(dialog.getByRole('button', { name: 'Clear' }))
    const confirm = within(await screen.findByRole('alertdialog', { name: 'Clear the fast start store?' }))
    expect(sent('DELETE', '/api/v1/admin/download-clients/c3/fast-start')).toHaveLength(0)
    fireEvent.click(confirm.getByRole('button', { name: 'Clear' }))
    await waitFor(() => expect(sent('DELETE', '/api/v1/admin/download-clients/c3/fast-start')).toHaveLength(1))
    expect(await dialog.findByText('0 GB of 20 GB · 0 files (0 filled ahead)')).toBeTruthy()
    expect(sent('GET', '/api/v1/admin/download-clients/c3/fast-start').length).toBeGreaterThan(reads)
  })

  test('the card chip shows the store use, or that fast start is off', async () => {
    server = fakeServer([saved, { ...usenet, id: 'c4', name: 'Spare', fast_start: false }], [], [], { fastStart: { c3: stats(), c4: stats() } })
    vi.stubGlobal('fetch', server.fetcher)
    renderPage('/download/clients')
    const list = await screen.findByRole('list', { name: 'Download Clients' })
    const card = (name: string) => within(within(list).getByRole('button', { name: `Edit ${name}` }).closest('li')!)
    expect(await card('News').findByText('Fast start 12.4 / 20 GB')).toBeTruthy()
    const off = card('Spare').getByText('Fast start off')
    expect(off.closest('.card-chip')!.hasAttribute('data-muted')).toBe(true)
    expect(sent('GET', '/api/v1/admin/download-clients/c4/fast-start')).toHaveLength(0)
  })
})

test('searches, shows each verdict and grabs a release', async () => {
  const timeout = vi.spyOn(AbortSignal, 'timeout')
  renderPage('/releases')
  const form = await screen.findByRole('form', { name: 'Search for releases' })
  fireEvent.change(within(form).getByLabelText('Title'), { target: { value: 'The Movie' } })
  fireEvent.change(within(form).getByLabelText('Year'), { target: { value: '2021' } })
  await waitFor(() => expect((within(form).getByRole('button', { name: 'Search' }) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(within(form).getByRole('button', { name: 'Search' }))
  expect(await screen.findByText('1 accepted of 2 releases from 2 indexers.')).toBeTruthy()
  expect(screen.getByText(/Other was not asked: the request limit set for the indexer is used up\./)).toBeTruthy()
  expect(screen.getByText(/Saved results from Feed/)).toBeTruthy()
  expect(sent('POST', '/api/v1/admin/release-searches')[0]!.body).toMatchObject({ kind: 'movie', title: 'The Movie', year: 2021, profile_id: 'p1' })
  expect(timeout).toHaveBeenCalledWith(180_000)
  timeout.mockRestore()
  expect(screen.getByText('Rank 1')).toBeTruthy()
  expect(screen.getByText('CAM is not allowed in the profile.')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Grab The.Movie.2021.1080p.WEB-DL-GRP' }))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/grabs')).toHaveLength(1))
  expect(sent('POST', '/api/v1/admin/grabs')[0]!.body).toMatchObject({
    title: 'The.Movie.2021.1080p.WEB-DL-GRP', protocol: 'usenet', download_url: 'https://feed.example/get/The.Movie.2021.1080p.WEB-DL-GRP', quality: 'webdl-1080p',
  })

  // Saved results can be skipped.
  fireEvent.click(screen.getByRole('button', { name: 'Ask again' }))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/release-searches')).toHaveLength(2))
  expect(sent('POST', '/api/v1/admin/release-searches')[1]!.body).toMatchObject({ refresh: true })
  await waitFor(() => expect(screen.queryByText(/Saved results from Feed/)).toBeNull())
})

test('removes a blocked release', async () => {
  renderPage('/download/blocklist')
  fireEvent.click(await screen.findByRole('button', { name: 'Remove Bad.Release from the blocklist' }))
  expect(await screen.findByText('No release is blocked.')).toBeTruthy()
})

test('the Download page is the queue, with no tabs or page buttons; its other pages share one tab strip', async () => {
  renderPage('/download')
  expect(await screen.findByRole('table', { name: 'Queue' })).toBeTruthy()
  expect(screen.queryByRole('tab')).toBeNull()
  expect(screen.queryByRole('button', { name: 'History' })).toBeNull()
  cleanup()
  renderPage('/download/history')
  expect(await screen.findByText('Done.Release')).toBeTruthy()
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['History', 'Blocklist', 'Indexers', 'Download Clients'])
  fireEvent.click(screen.getByRole('tab', { name: 'Blocklist' }))
  expect(await screen.findByRole('button', { name: 'Remove Bad.Release from the blocklist' })).toBeTruthy()
})

test('an old link to a Download tab opens its page', async () => {
  renderPage('/download?tab=blocklist')
  expect(await screen.findByRole('button', { name: 'Remove Bad.Release from the blocklist' })).toBeTruthy()
})

test('the queue shows live progress, and a download can be removed and blocked', async () => {
  renderPage('/download')
  const table = await screen.findByRole('table', { name: 'Queue' })
  expect(await within(table).findByText('Busy.Release')).toBeTruthy()
  expect(within(table).getByText('Downloading')).toHaveClass('tone-positive')
  expect(within(table).getByText('75%')).toBeTruthy()
  expect(within(table).getByText('1.5 of 2.0 GB · 1 h 5 min left')).toBeTruthy()
  expect(within(table).getByText('WEBDL-1080p').closest('.pill')).toHaveClass('pill', 'neutral')
  expect(screen.getByText('in the queue', { exact: false }).closest('.dl-summary')).toHaveTextContent('1 in the queue1 downloading500 MB left')
  fireEvent.click(within(table).getByRole('button', { name: 'Remove Busy.Release' }))
  const dialog = await screen.findByRole('alertdialog')
  expect(within(dialog).getByRole('switch', { name: 'Add the release to the blocklist' })).toHaveAttribute('aria-checked', 'true')
  fireEvent.click(within(dialog).getByRole('button', { name: 'Remove' }))
  expect(await screen.findByText('Nothing is downloading.')).toBeTruthy()
  expect(server.calls.some((c) => c.method === 'DELETE' && c.path === '/api/v1/admin/grabs/q1')).toBe(true)
  expect(server.fetcher.mock.calls.some(([u]) => String(u).includes('/grabs/q1?blocklist=true'))).toBe(true)
})

test('the queue shows the quality key when moss sends no name for it', async () => {
  server = fakeServer([], [{ ...{ id: 'q9', client_id: 'c1', client_name: 'SAB', client_item_id: 'nzo_q9', protocol: 'usenet', indexer_id: 'i1', release_title: 'Odd.Release', guid: 'q9', info_hash: null, size: 1, quality: 'odd-key', quality_name: null, custom_formats: [], languages: [], target: null, state: 'downloading', message: null, created_at: T, updated_at: T }, live: { status: 'downloading', total_bytes: 100, remaining_bytes: 50, eta_seconds: 10, message: null, seeding: false }, client_error: null, can_pause: true }])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download')
  const table = await screen.findByRole('table', { name: 'Queue' })
  expect(await within(table).findByText('odd-key')).toBeTruthy()
})

test('the queue shows a failed import with its reason, and Retry import calls moss', async () => {
  server = fakeServer([], [{
    ...{ id: 'q2', client_id: 'c1', client_name: 'SAB', client_item_id: 'nzo_q2', protocol: 'usenet', indexer_id: 'i1', release_title: 'Stuck.Release', guid: 'q2', info_hash: null, size: 1, quality: 'webdl-1080p', quality_name: 'WEBDL-1080p', custom_formats: [], languages: [], target: null, created_at: T, updated_at: T },
    state: 'import_failed', message: 'No episode matches', live: null, client_error: null,
  }])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download')
  const table = await screen.findByRole('table', { name: 'Queue' })
  const status = await within(table).findByText('Import failed')
  expect(status).toHaveClass('tone-negative')
  expect(status.closest('td')).toHaveAttribute('title', 'No episode matches')
  expect(within(table).getByText('No episode matches')).toHaveClass('dl-t3', 'dl-error')
  expect(status.closest('td')?.querySelector('.dl-bar')).toBeNull()
  expect(document.querySelector('.dl-summary')).toHaveTextContent('2 in the queue1 downloading1 needs you500 MB left')
  expect(within(table).queryByRole('button', { name: 'Retry import of Busy.Release' })).toBeNull()
  fireEvent.click(within(table).getByRole('button', { name: 'Retry import of Stuck.Release' }))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/grabs/q2/import')).toHaveLength(1))
  expect(await screen.findByText('Trying the import again…')).toBeTruthy()
})

test('a queue row links its title and episode to the title page, and shows its formats and languages', async () => {
  server = fakeServer([], [{
    ...{ id: 'q3', client_id: 'c1', client_name: 'SAB', client_item_id: 'nzo_q3', protocol: 'usenet', indexer_id: 'i1', release_title: 'Slime.S03E12.1080p.BluRay', guid: 'q3', info_hash: null, size: 1, quality: 'bluray-1080p', quality_name: 'Bluray-1080p', created_at: T, updated_at: T },
    custom_formats: [{ name: 'Anime BD Tier 03', score: 1200 }, { name: 'Bad group', score: -5 }], languages: ['Japanese'],
    target: { kind: 'episode', library_id: 'l1', title: 'Slime', title_id: 'se1', season: 3, episodes: [{ number: 12, id: 'ep12', title: 'Fury' }] },
    state: 'downloading', message: null, live: null, client_error: null,
  }])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download')
  const table = await screen.findByRole('table', { name: 'Queue' })
  expect(await within(table).findByRole('link', { name: 'Slime' })).toHaveAttribute('href', '/title/se1')
  expect(within(table).getByRole('link', { name: '3x12' })).toHaveAttribute('href', '/title/se1?episode=ep12')
  const formats = within(table).getByText('Anime BD Tier 03').closest('td')!
  expect(formats).toHaveAttribute('title', 'Anime BD Tier 03 +1200, Bad group -5, Japanese')
  expect(within(formats).getByText('+1200')).toHaveClass('dl-cf-score')
  expect(within(formats).getByText('Japanese')).toHaveClass('dl-lang')
})

test('client settings: the import and redownload options default, and are sent for a torrent and a usenet client', async () => {
  renderPage('/download/clients')
  const list = await screen.findByRole('list', { name: 'Download Clients' })
  const posted = () => sent('POST', '/api/v1/admin/download-clients')
  const add = async (protocol: string, name?: string) => {
    fireEvent.click(within(list).getByRole('button', { name: /Add download client/ }))
    const dialog = await screen.findByRole('dialog', { name: 'Add Download Client' })
    const form = within(within(dialog).getByRole('form', { name: 'Add Download Client' }))
    fireEvent.click(form.getByRole('radio', { name: protocol }))
    if (name) fireEvent.click(form.getByRole('radio', { name }))
    fireEvent.click(within(dialog).getByRole('button', { name: 'Next' }))
    fireEvent.click(within(dialog).getByRole('tab', { name: 'Cleanup' }))
    return { panel: within(dialog), form }
  }

  let { panel, form } = await add('Torrent', 'Torrent Engine')
  const when = form.getByLabelText('When an import fails')
  expect(when).toHaveProperty('value', 'wait')
  expect(within(when).getAllByRole('option').map((o) => o.textContent)).toEqual(['Wait for me', 'Search for another release'])
  expect(form.getByRole('switch', { name: 'Search again after a failed download' })).toHaveAttribute('aria-checked', 'true')
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(1))
  expect(posted()[0]!.body).toMatchObject({ kind: 'torrent', on_import_failure: 'wait', redownload_failed: true })

  ;({ panel, form } = await add('Torrent', 'Torrent Engine'))
  fireEvent.change(form.getByLabelText('When an import fails'), { target: { value: 'research' } })
  fireEvent.click(form.getByRole('switch', { name: 'Search again after a failed download' }))
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(2))
  expect(posted()[1]!.body).toMatchObject({ kind: 'torrent', on_import_failure: 'research', redownload_failed: false })

  ;({ panel, form } = await add('Usenet'))
  fireEvent.change(form.getByLabelText('When an import fails'), { target: { value: 'research' } })
  fireEvent.click(form.getByRole('switch', { name: 'Search again after a failed download' }))
  fireEvent.click(panel.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(posted()).toHaveLength(3))
  expect(posted()[2]!.body).toMatchObject({ kind: 'usenet', on_import_failure: 'research', redownload_failed: false })
})

test('the history loads older downloads on request', async () => {
  renderPage('/download/history')
  expect(await screen.findByText('Done.Release')).toBeTruthy()
  expect(screen.getByText('Imported')).toHaveClass('pill', 'positive')
  expect(document.querySelector('.dl-summary')).toHaveTextContent('1 download1 imported')
  const grabbed = screen.getByText('Done.Release').closest('tr')!.querySelector('td.dl-when')!
  expect(grabbed).toHaveAttribute('title', new Date(T).toLocaleString())
  expect(within(grabbed as HTMLElement).getByText('SAB')).toHaveClass('dl-t2')
  fireEvent.click(screen.getByRole('button', { name: 'Show older downloads' }))
  expect(await screen.findByText('Older.Release')).toBeTruthy()
  expect(screen.getByText('Failed')).toHaveClass('pill', 'negative')
  expect(screen.getByText('CRC failed')).toHaveClass('dl-t2')
  expect(document.querySelector('.dl-summary')).toHaveTextContent('2 downloads1 imported1 failed')
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Show older downloads' })).toBeNull())
})

describe('the Requests page', () => {
  const at = (minutes: number) => new Date(Date.parse(T) + minutes * 60_000).toISOString()
  /** One request in each section: r1 (the server's own) waits, r2 and r3 are in progress, r4 was added, r5 declined. */
  const everySection = [
    { id: 'r2', title: 'Ashfall', year: 2019, kind: 'episode', season: 1, state: 'wanted', job_id: 'j7', episodes_total: 12, episodes_covered: 6, requested_by: 'Bob', updated_at: at(3) },
    { id: 'r3', title: 'Long Road', state: 'grabbed', grab_id: 'q1', updated_at: at(2) },
    { id: 'r4', title: 'Harbor', state: 'available', updated_at: at(1) },
    { id: 'r5', title: 'Old Film', state: 'declined', reason: 'Not on this server', updated_at: at(1) },
  ]
  /** A fresh server with `extra` requests; `only` drops the server's own waiting request r1. */
  const useServer = (extra: Record<string, unknown>[], only = false) => {
    cleanup()
    server = fakeServer([], [], extra, { requestsOnly: only })
    vi.stubGlobal('fetch', server.fetcher)
  }
  const section = (name: string) => screen.findByRole('region', { name })
  const requestCalls = () => server.calls.filter((c) => c.method === 'GET' && c.path === '/api/v1/requests').map((c) => new URL(c.url, 'http://moss').searchParams)

  test('shows each section with its count from total, one query per section', async () => {
    useServer(everySection)
    renderPage('/requests')
    const waiting = await section('Waiting for approval')
    expect(within(waiting).getByText('1')).toHaveClass('rq-count')
    expect(within(waiting).getByRole('heading', { name: 'The Movie' })).toBeTruthy()
    expect(within(waiting).getByText('2021')).toBeTruthy()
    expect(within(waiting).getByText(/^Alice asked /)).toBeTruthy()

    const progress = await section('In progress')
    expect(within(progress).getByText('2')).toHaveClass('rq-count')
    expect(within(progress).getByText('6 of 12 episodes')).toBeTruthy()
    expect(within(progress).getByText('2019 · Season 1 · Bob')).toBeTruthy()
    expect(within(progress).getByText('Not found yet').closest('.kow-pill')).toHaveClass('warning')
    expect(within(progress).getByText('Downloading').closest('.kow-pill')).toHaveClass('running')
    expect(within(progress).getByRole('link', { name: 'View job for Ashfall (2019) · season 1' })).toHaveAttribute('href', adminPath('/jobs/j7'))
    expect(within(progress).getByRole('link', { name: 'View downloads for Long Road (2021)' })).toHaveAttribute('href', adminPath('/download?request=r3'))
    // A film has no episode bar.
    expect(within(progress).getAllByText(/episodes$/)).toHaveLength(1)

    const added = await section('Recently added')
    expect(within(added).getByText('Harbor')).toBeTruthy()

    const closed = await section('Closed')
    // Folded: the rows are there but closed and inert.
    const rows = closed.querySelector('.kow-collapse')!
    expect(rows).not.toHaveAttribute('data-open')
    expect(rows).toHaveAttribute('inert')
    fireEvent.click(within(closed).getByRole('button', { name: 'Show closed requests' }))
    await waitFor(() => expect(rows).toHaveAttribute('data-open'))
    expect(within(closed).getByText('Old Film (2021)')).toBeTruthy()
    expect(within(closed).getByText(/^Declined · Not on this server · Alice · /)).toBeTruthy()

    const asked = requestCalls().map((q) => [q.get('state'), q.get('limit'), q.get('all')])
    expect(asked).toEqual(expect.arrayContaining([
      ['pending', '12', 'true'], ['wanted,grabbed', '10', 'true'], ['available', '12', 'true'], ['declined,cancelled', '5', 'true'],
    ]))
    expect(new Set(asked.map((a) => a[0]))).toEqual(new Set(['pending', 'wanted,grabbed', 'available', 'declined,cancelled']))
  })

  test('Search now searches a request that was not found yet', async () => {
    useServer(everySection)
    renderPage('/requests')
    const progress = await section('In progress')
    expect(within(progress).queryByRole('button', { name: /Search now for Long Road/ })).toBeNull()
    fireEvent.click(within(progress).getByRole('button', { name: 'Search now for Ashfall (2019) · season 1' }))
    await waitFor(() => expect(sent('POST', '/api/v1/admin/requests/r2/search')).toHaveLength(1))
    expect(await screen.findByText('Search started.')).toBeTruthy()
  })

  test('Approve approves the request, which then leaves Waiting', async () => {
    renderPage('/requests')
    const waiting = await section('Waiting for approval')
    fireEvent.click(within(waiting).getByRole('button', { name: 'Approve The Movie (2021)' }))
    await waitFor(() => expect(sent('POST', '/api/v1/admin/requests/r1/approve')).toHaveLength(1))
    expect(await screen.findByText('Approved the request.')).toBeTruthy()
    const progress = await section('In progress')
    expect(await within(progress).findByText('The Movie')).toBeTruthy()
    expect(screen.queryByRole('region', { name: 'Waiting for approval' })).toBeNull()
    expect(screen.getByText('No request waits for approval.')).toBeTruthy()
  })

  test('Decline asks first and sends the reason; with no reason it sends none', async () => {
    useServer([{ id: 'r2', title: 'Second' }])
    renderPage('/requests')
    const waiting = await section('Waiting for approval')
    fireEvent.click(within(waiting).getByRole('button', { name: 'Decline The Movie (2021)' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Decline the request?' })
    expect(sent('POST', '/api/v1/admin/requests/r1/decline')).toHaveLength(0)
    fireEvent.change(within(dialog).getByLabelText('Reason'), { target: { value: 'Not on this server' } })
    fireEvent.click(within(dialog).getByRole('button', { name: 'Decline' }))
    await waitFor(() => expect(sent('POST', '/api/v1/admin/requests/r1/decline')).toHaveLength(1))
    expect(sent('POST', '/api/v1/admin/requests/r1/decline')[0]!.body).toEqual({ reason: 'Not on this server' })
    expect(await screen.findByText('Declined the request.')).toBeTruthy()
    await waitFor(() => expect(screen.queryByRole('alertdialog', { name: 'Decline the request?' })).toBeNull())

    fireEvent.click(within(await section('Waiting for approval')).getByRole('button', { name: 'Decline Second (2021)' }))
    const again = await screen.findByRole('alertdialog', { name: 'Decline the request?' })
    expect(within(again).getByLabelText('Reason')).toHaveValue('')
    fireEvent.click(within(again).getByRole('button', { name: 'Decline' }))
    await waitFor(() => expect(sent('POST', '/api/v1/admin/requests/r2/decline')).toHaveLength(1))
    expect(sent('POST', '/api/v1/admin/requests/r2/decline')[0]!.body).toEqual({})
  })

  test('a waiting card shows the backdrop and the logo when moss has them, and the title as text when not', async () => {
    useServer([{
      id: 'r2', title: 'Ashfall', poster_url: '/images/requests/r2/poster', backdrop_url: '/images/requests/r2/backdrop', logo_url: '/images/requests/r2/logo',
    }])
    renderPage('/requests')
    const waiting = await section('Waiting for approval')
    const [plain, rich] = within(waiting).getAllByRole('listitem')
    // r1 has no art: a plain block and the title as text.
    expect(plain!.querySelector('.rq-card-art')).toHaveAttribute('data-art', 'none')
    expect(plain!.querySelector('img')).toBeNull()
    expect(within(plain!).getByRole('heading', { name: 'The Movie' })).toHaveTextContent('The Movie')

    expect(rich!.querySelector('.rq-card-art')).toHaveAttribute('data-art', 'backdrop')
    const backdrop = rich!.querySelector('img.rq-card-backdrop')!
    expect(backdrop.getAttribute('src')).toMatch(/\/images\/requests\/r2\/backdrop\?w=640$/)
    expect(backdrop.getAttribute('srcset')).toMatch(/backdrop\?w=320 320w, .*backdrop\?w=640 640w, .*backdrop\?w=1920 1920w$/)
    expect(backdrop).toHaveAttribute('alt', '')
    const logo = within(rich!).getByRole('img', { name: 'Ashfall' })
    expect(logo.getAttribute('src')).toMatch(/\/images\/requests\/r2\/logo\?w=320$/)
    expect(within(rich!).getByRole('heading', { name: 'Ashfall' })).not.toHaveTextContent('Ashfall')
  })

  test('the request pictures are asked of moss at the width of the place that draws them', async () => {
    vi.stubGlobal('devicePixelRatio', 3)
    useServer([
      { id: 'r2', title: 'Ashfall', poster_url: '/images/requests/r2/poster', backdrop_url: '/images/requests/r2/backdrop', logo_url: '/images/requests/r2/logo' },
      { id: 'r4', title: 'Harbor', state: 'available', poster_url: '/images/requests/r4/poster', updated_at: at(1) },
      { id: 'r6', title: 'Quay', state: 'wanted', poster_url: '/images/requests/r6/poster' },
    ])
    renderPage('/requests')
    const waiting = await section('Waiting for approval')
    const rich = within(waiting).getAllByRole('listitem')[1]!
    expect(rich.querySelector('img.rq-card-backdrop')!.getAttribute('src')).toMatch(/backdrop\?w=1280$/) // 400px at 3 times
    expect(within(rich).getByRole('img', { name: 'Ashfall' }).getAttribute('src')).toMatch(/logo\?w=960$/) // 220px
    const progress = await section('In progress')
    expect(progress.querySelector('.rq-thumb img')!.getAttribute('src')).toMatch(/poster\?w=320$/) // 36px
    const added = await section('Recently added')
    expect(added.querySelector('img')!.getAttribute('src')).toMatch(/\/images\/requests\/r4\/poster\?w=640$/) // 110px
  })

  test('an in-progress row shows the poster when moss has one, and the first letter when not', async () => {
    useServer([
      { id: 'r2', title: 'Ashfall', state: 'wanted', poster_url: '/images/requests/r2/poster' },
      { id: 'r3', title: 'harbor', state: 'grabbed', grab_id: 'q1' },
    ])
    renderPage('/requests')
    const progress = await section('In progress')
    const thumbs = [...progress.querySelectorAll('.rq-thumb')]
    const byName = (name: string) => thumbs.find((t) => t.closest('li')!.textContent!.includes(name))!
    expect(byName('Ashfall').querySelector('img')!.getAttribute('src')).toMatch(/\/images\/requests\/r2\/poster\?w=320$/)
    expect(byName('harbor').querySelector('img')).toBeNull()
    expect(byName('harbor')).toHaveTextContent('H')
  })

  test('See all opens the table of the section\'s states, and the chip goes back to the sections', async () => {
    useServer(everySection)
    renderPage('/requests')
    const link = within(await section('In progress')).getByRole('link', { name: 'See all: In progress' })
    expect(link).toHaveAttribute('href', adminPath('/requests?state=wanted,grabbed'))
    fireEvent.click(link)
    const table = await screen.findByRole('table', { name: 'In progress' })
    expect(await within(table).findByText('Ashfall (2019) · season 1')).toBeTruthy()
    expect(within(table).getByText('Long Road (2021)')).toBeTruthy()
    expect(within(table).queryByText('The Movie (2021)')).toBeNull()
    expect(within(table).queryByText('Harbor (2021)')).toBeNull()
    // The table asks for every request in those states: no limit.
    expect(requestCalls().some((q) => q.get('state') === 'wanted,grabbed' && !q.has('limit'))).toBe(true)
    fireEvent.click(screen.getByRole('link', { name: 'Show all sections' }))
    expect(await section('Waiting for approval')).toBeTruthy()
  })

  test('See all for Waiting is the waiting table, oldest first, with Approve and Decline', async () => {
    useServer([{ id: 'r2', title: 'Newer', created_at: at(5) }])
    renderPage('/requests?state=pending')
    const table = await screen.findByRole('table', { name: 'Waiting for approval' })
    await waitFor(() => expect(within(table).getAllByRole('row')).toHaveLength(3))
    expect(within(table).getAllByRole('row').slice(1).map((r) => r.textContent)).toEqual([
      expect.stringContaining('The Movie (2021)'), expect.stringContaining('Newer (2021)'),
    ])
    expect(within(table).queryByRole('columnheader', { name: 'State' })).toBeNull()
    expect(within(table).getAllByRole('button', { name: 'Approve' })).toHaveLength(2)
    expect(within(table).queryByRole('button', { name: 'Cancel' })).toBeNull()
  })

  test('a state that moss does not know shows the sections; the old ?tab=all opens the sections', async () => {
    renderPage('/requests?state=bogus')
    expect(await section('Waiting for approval')).toBeTruthy()
    expect(screen.queryByRole('table')).toBeNull()
    cleanup()
    renderPage('/requests?tab=all')
    expect(await section('Waiting for approval')).toBeTruthy()
    expect(screen.queryByRole('table')).toBeNull()
  })

  test('with nothing in progress, In progress is one quiet line', async () => {
    renderPage('/requests')
    expect(await section('Waiting for approval')).toBeTruthy()
    expect(screen.queryByRole('region', { name: 'In progress' })).toBeNull()
    expect(screen.getByText(/^kownip is not searching for or downloading a request\./).closest('.rq-quiet')).toHaveTextContent(/^In progress/)
    expect(screen.queryByText('All caught up')).toBeNull()
  })

  test('with nothing waiting and nothing in progress, one "All caught up" panel; the other sections stay', async () => {
    useServer([{ id: 'r2', title: 'Harbor', state: 'available' }, { id: 'r3', title: 'Old Film', state: 'cancelled' }], true)
    renderPage('/requests')
    const done = await section('All caught up')
    expect(within(done).getByText(/^No request waits for approval, and kownip is not searching/)).toBeTruthy()
    expect(screen.queryByRole('region', { name: 'Waiting for approval' })).toBeNull()
    expect(screen.queryByRole('region', { name: 'In progress' })).toBeNull()
    expect(screen.queryByText('No request waits for approval.')).toBeNull()
    expect(screen.queryByText(/An approved request shows here/)).toBeNull()
    expect(await section('Recently added')).toBeTruthy()
    expect(await section('Closed')).toBeTruthy()
  })

  test('with no request at all, the page says so and shows no section', async () => {
    useServer([], true)
    renderPage('/requests')
    expect(await screen.findByText('Nobody asked for a title yet.')).toBeTruthy()
    expect(screen.queryByRole('region')).toBeNull()
    expect(screen.queryByText('All caught up')).toBeNull()
  })

  test('nothing waiting while a request is in progress: Waiting is one quiet line', async () => {
    useServer([{ id: 'r2', title: 'Ashfall', state: 'wanted' }], true)
    renderPage('/requests')
    expect(await section('In progress')).toBeTruthy()
    expect(screen.queryByRole('region', { name: 'Waiting for approval' })).toBeNull()
    expect(screen.getByText('No request waits for approval.').closest('.rq-quiet')).toHaveTextContent(/^Waiting for approval/)
    expect(screen.queryByText('All caught up')).toBeNull()
  })

  test('more waiting requests than the section shows: the count and the rail badge say how many in all', async () => {
    useServer(Array.from({ length: 13 }, (_, i) => ({ id: `w${i}`, title: `Wait ${i}`, created_at: at(i + 1) })))
    renderPage('/requests')
    const waiting = await section('Waiting for approval')
    expect(within(waiting).getByText('14')).toHaveClass('rq-count')
    expect(within(waiting).getAllByRole('listitem')).toHaveLength(12)
    expect(await screen.findByRole('link', { name: 'Requests, 14 waiting' })).toBeTruthy()
  })

  test('the request settings stay their own page', async () => {
    renderPage('/requests/settings')
    expect(await screen.findByRole('switch', { name: 'Requests need approval' })).toBeTruthy()
    expect(screen.queryByRole('region', { name: 'Waiting for approval' })).toBeNull()
  })
})

test('the request settings change approval and a library default profile', async () => {
  renderPage('/requests/settings')
  const approval = await screen.findByRole('switch', { name: 'Requests need approval' })
  expect(approval).toHaveAttribute('aria-checked', 'true')
  fireEvent.click(approval)
  await waitFor(() => expect(sent('PATCH', '/api/v1/admin/config')).toHaveLength(1))
  expect(sent('PATCH', '/api/v1/admin/config')[0]!.body).toEqual({ KOWNIP_ACQUISITION_REQUIRE_APPROVAL: 'false' })
  await waitFor(() => expect(screen.getByRole('switch', { name: 'Requests need approval' })).toHaveAttribute('aria-checked', 'false'))

  const select = await screen.findByLabelText('Films')
  await waitFor(() => expect(within(select).getByRole('option', { name: 'HD' })).toBeTruthy())
  fireEvent.change(select, { target: { value: 'p1' } })
  await waitFor(() => expect(sent('PUT', '/api/v1/admin/libraries/l1/quality-profile')).toHaveLength(1))
  expect(sent('PUT', '/api/v1/admin/libraries/l1/quality-profile')[0]!.body).toEqual({ profile_id: 'p1' })
})

test('requestTitle: the season, "all seasons" for a series request with no season, nothing for a film', async () => {
  const { requestTitle } = await import('./acquisition/requestModel')
  const r = { title: 'Ashfall', year: 2019, metadata_id: 's1', kind: 'episode', season: 2, episodes: [1, 2] } as Parameters<typeof requestTitle>[0]
  expect(requestTitle(r)).toBe('Ashfall (2019) · season 2 · episodes 1, 2')
  expect(requestTitle({ ...r, season: null, episodes: [] })).toBe('Ashfall (2019) · all seasons')
  expect(requestTitle({ ...r, kind: 'movie', season: null, episodes: [] })).toBe('Ashfall (2019)')
})

test('queueStatus: the stage names of the title page, moss\'s import state first', async () => {
  const { queueStatus, progress } = await import('./acquisition/queueModel')
  type Entry = Parameters<typeof queueStatus>[0]
  const live = { status: 'downloading', total_bytes: 2_000_000_000, remaining_bytes: 500_000_000, eta_seconds: 60, message: null, seeding: false }
  const e = (over: Record<string, unknown>) => ({ state: 'downloading', client_name: 'SAB', client_error: null, live, ...over }) as unknown as Entry
  expect(queueStatus(e({}))).toBe('Downloading')
  expect(queueStatus(e({ live: { ...live, status: 'queued' } }))).toBe('Sent to SAB')
  const checking = e({ live: { ...live, status: 'checking', step: 'Reading PAR2', step_percent: 40 } })
  expect(queueStatus(checking)).toBe('Verifying · Reading PAR2 · 40%')
  expect(progress(checking)).toBe('')
  expect(queueStatus(e({ live: { ...live, status: 'checking', step: null, step_percent: null } }))).toBe('Verifying')
  expect(queueStatus(e({ live: { ...live, status: 'paused' } }))).toBe('Paused')
  expect(queueStatus(e({ live: { ...live, status: 'warning' } }))).toBe('Stalled')
  expect(queueStatus(e({ live: { ...live, status: 'failed' } }))).toBe('Download failed')
  expect(queueStatus(e({ live: { ...live, status: 'completed' } }))).toBe('Importing')
  expect(queueStatus(e({ state: 'completed', live: null }))).toBe('Importing')
  expect(queueStatus(e({ state: 'importing', live: { ...live, status: 'completed' } }))).toBe('Importing')
  expect(queueStatus(e({ state: 'imported', live: { ...live, status: 'completed', seeding: true } }))).toBe('Adding to library')
  expect(queueStatus(e({ state: 'import_failed' }))).toBe('Import failed')
  expect(queueStatus(e({ live: { ...live, seeding: true } }))).toBe('Seeding')
  expect(queueStatus(e({ live: null, client_error: 'refused' }))).toBe('Client not reached')
})

describe('download row helpers', () => {
  const live = { status: 'downloading', total_bytes: 2_200_000_000, remaining_bytes: 800_000_000, eta_seconds: 240, message: null, seeding: false, step: null, step_percent: null }
  const entry = async () => {
    const mod = await import('./acquisition/queueModel')
    type Entry = Parameters<typeof mod.statusTone>[0]
    const e = (over: Record<string, unknown>) => ({ state: 'downloading', release_title: 'Rel', target: null, client_name: 'SAB', client_error: null, message: null, live, ...over }) as unknown as Entry
    return { ...mod, e }
  }

  const ids = { imdb_id: null, tmdb_id: null }
  test('targetTitle: a film with its year, a show by its name, the release with no target', async () => {
    const { targetTitle } = await import('./acquisition/queueModel')
    expect(targetTitle({ release_title: 'R', target: { kind: 'movie', library_id: 'l', title: 'Dune', year: 2021, ...ids } })).toBe('Dune (2021)')
    expect(targetTitle({ release_title: 'R', target: { kind: 'episode', library_id: 'l', title: 'Ashfall', year: null, ...ids, season: 1 } })).toBe('Ashfall')
    expect(targetTitle({ release_title: 'Some.Release', target: null })).toBe('Some.Release')
  })

  test('episodeLabel: one episode, an absolute number, a range, a season pack, a film, no target', async () => {
    const { episodeLabel } = await import('./acquisition/queueModel')
    const ep = (season: number | undefined, episodes: { number: number; title: string; absolute?: number }[]) => ({ kind: 'episode' as const, library_id: 'l', title: 'S', year: null, ...ids, season, episodes })
    expect(episodeLabel(ep(3, [{ number: 12, title: 'The Long Night' }]))).toEqual({ main: '3x12', sub: 'The Long Night' })
    expect(episodeLabel(ep(3, [{ number: 12, absolute: 60, title: '' }]))).toEqual({ main: '3x12', absolute: 60 })
    expect(episodeLabel(ep(2, Array.from({ length: 10 }, (_, i) => ({ number: 10 - i, title: `E${10 - i}` }))))).toEqual({ main: '2x01–10', sub: '10 episodes' })
    expect(episodeLabel(ep(2, []))).toEqual({ main: 'Season 2' })
    expect(episodeLabel({ kind: 'movie', library_id: 'l', title: 'Dune', year: null, ...ids })).toEqual({ main: 'Film' })
    expect(episodeLabel(null)).toBeNull()
  })

  test('titleHref and episodeHref: the row the grab names, its first episode; nothing without the ids', async () => {
    const { titleHref, episodeHref } = await import('./acquisition/queueModel')
    const show = { kind: 'episode' as const, library_id: 'l', title: 'S', year: null, ...ids, title_id: 'se1', season: 2, episodes: [{ number: 5, title: 'Five', id: 'ep5' }, { number: 3, title: 'Three', id: 'ep3' }] }
    expect(titleHref(show)).toBe('/title/se1')
    expect(episodeHref(show)).toBe('/title/se1?episode=ep3')
    expect(episodeHref({ ...show, episodes: [] })).toBeNull()
    expect(episodeHref({ ...show, episodes: [{ number: 3, title: 'Three' }] })).toBeNull()
    const film = { kind: 'movie' as const, library_id: 'l', title: 'Dune', year: null, ...ids, title_id: 'm1' }
    expect(titleHref(film)).toBe('/title/m1')
    expect(episodeHref(film)).toBeNull()
    expect(titleHref({ kind: 'movie', library_id: 'l', title: 'Dune', year: null, ...ids })).toBeNull()
    expect(titleHref(null)).toBeNull()
  })

  test('statusTone: green while it moves, amber when it waits, red when it needs you', async () => {
    const { statusTone, e } = await entry()
    expect(statusTone(e({}))).toBe('positive')
    expect(statusTone(e({ state: 'importing' }))).toBe('positive')
    expect(statusTone(e({ live: { ...live, status: 'paused' } }))).toBe('warning')
    expect(statusTone(e({ live: { ...live, status: 'warning' } }))).toBe('warning')
    expect(statusTone(e({ live: { ...live, status: 'checking', step: 'Waiting for the Usenet provider' } }))).toBe('warning')
    expect(statusTone(e({ live: { ...live, status: 'failed' } }))).toBe('negative')
    expect(statusTone(e({ state: 'import_failed' }))).toBe('negative')
    expect(statusTone(e({ live: null, client_error: 'refused' }))).toBe('negative')
    expect(statusTone(e({ live: { ...live, status: 'queued' } }))).toBe('muted')
    expect(statusTone(e({ live: { ...live, status: 'checking', step: 'Checking articles' } }))).toBe('muted')
    expect(statusTone(e({ live: null }))).toBe('muted')
  })

  test('statusWord: the status of queueStatus without the check\'s step or the client\'s name', async () => {
    const { statusWord, e } = await entry()
    expect(statusWord(e({ live: { ...live, status: 'checking', step: 'Reading PAR2', step_percent: 40 } }))).toBe('Verifying')
    expect(statusWord(e({ live: { ...live, status: 'queued' } }))).toBe('Sent to client')
    expect(statusWord(e({ state: 'import_failed' }))).toBe('Import failed')
    expect(statusWord(e({}))).toBe('Downloading')
  })

  test('progressPercent: the download\'s percent, the check\'s while it checks, none when unknown or failed', async () => {
    const { progressPercent, e } = await entry()
    expect(progressPercent(e({}))).toBe(63)
    expect(progressPercent(e({ live: { ...live, status: 'checking', step: 'Reading PAR2', step_percent: 40.7 } }))).toBe(40)
    expect(progressPercent(e({ live: { ...live, status: 'checking', step: 'Waiting for the Usenet provider', step_percent: 0 } }))).toBeNull()
    expect(progressPercent(e({ live: { ...live, total_bytes: null } }))).toBeNull()
    expect(progressPercent(e({ state: 'import_failed' }))).toBeNull()
    expect(progressPercent(e({ live: null }))).toBeNull()
  })

  test('statusDetail: sizes and time left, the step, the client, or the error', async () => {
    const { statusDetail, e } = await entry()
    expect(statusDetail(e({}))).toEqual({ text: '1.4 of 2.2 GB · 4 min left', error: false })
    expect(statusDetail(e({ live: { ...live, status: 'paused', eta_seconds: null } }))).toEqual({ text: '1.4 of 2.2 GB', error: false })
    expect(statusDetail(e({ live: { ...live, status: 'checking', step: 'Reading PAR2', step_percent: 40 } }))).toEqual({ text: 'Reading PAR2', error: false })
    expect(statusDetail(e({ live: { ...live, status: 'checking', step: 'Waiting for the Usenet provider', eta_seconds: 120 } }))).toEqual({ text: 'Waiting for the Usenet provider · retrying in 2 min', error: false })
    expect(statusDetail(e({ live: { ...live, status: 'queued' } }))).toEqual({ text: 'SAB · 2.2 GB', error: false })
    expect(statusDetail(e({ live: { ...live, status: 'warning', message: 'No seeds' } }))).toEqual({ text: '1.4 of 2.2 GB · No seeds', error: false })
    expect(statusDetail(e({ state: 'import_failed', message: 'No episode matches' }))).toEqual({ text: 'No episode matches', error: true })
    expect(statusDetail(e({ live: null, client_error: 'connection refused' }))).toEqual({ text: 'connection refused', error: true })
    expect(statusDetail(e({ live: { ...live, status: 'failed', message: 'CRC failed' } }))).toEqual({ text: 'CRC failed', error: true })
  })

  test('queueSummary and historySummary: the counts of the summary lines', async () => {
    const { queueSummary, historySummary, e } = await entry()
    expect(queueSummary([
      e({}), e({}), e({ state: 'import_failed', live: null }), e({ live: null, client_error: 'x' }),
      e({ live: { ...live, status: 'warning' } }), e({ live: { ...live, status: 'paused' } }),
    ])).toEqual({ total: 6, downloading: 2, needsYou: 3, bytesLeft: 3_200_000_000 })
    expect(queueSummary([])).toEqual({ total: 0, downloading: 0, needsYou: 0, bytesLeft: 0 })
    const g = (state: string) => ({ state }) as never
    expect(historySummary([g('imported'), g('imported'), g('failed'), g('import_failed'), g('removed'), g('lost')]))
      .toEqual({ total: 6, imported: 2, failed: 2, removed: 1, lost: 1 })
  })

  test('shortDate: today, yesterday, this year, another year', async () => {
    const { shortDate } = await import('./acquisition/queueModel')
    const now = new Date(2026, 11, 3, 15, 0)
    expect(shortDate(new Date(2026, 11, 3, 14, 2).toISOString(), now)).toMatch(/^Today, /)
    expect(shortDate(new Date(2026, 11, 2, 9, 10).toISOString(), now)).toMatch(/^Yesterday, /)
    expect(shortDate(new Date(2026, 10, 29, 9, 47).toISOString(), now)).toContain('29')
    expect(shortDate(new Date(2025, 0, 5).toISOString(), now)).toContain('2025')
  })

  test('bytesOf: the part done in the unit of the whole', async () => {
    const { bytesOf } = await import('./acquisition/queueModel')
    expect(bytesOf(1_400_000_000, 2_200_000_000)).toBe('1.4 of 2.2 GB')
    expect(bytesOf(300_000_000, 1_600_000_000)).toBe('0.3 of 1.6 GB')
    expect(bytesOf(0, 700_000_000)).toBe('0 of 700 MB')
  })
})

test('the queue shows a checking release as Verifying', async () => {
  cleanup()
  server = fakeServer([], [{
    id: 'q2', client_id: 'c1', client_name: 'SAB', client_item_id: 'nzo_q2', protocol: 'usenet', indexer_id: 'i1', release_title: 'Check.Release', guid: 'q2',
    info_hash: null, size: 1_000_000_000, quality: 'webdl-1080p', quality_name: 'WEBDL-1080p', custom_formats: [], languages: [], target: null, state: 'downloading', message: null, created_at: T, updated_at: T,
    live: { status: 'checking', total_bytes: 1_000_000_000, remaining_bytes: 0, eta_seconds: null, message: null, seeding: false, step: 'Checking articles', step_percent: 72 },
    client_error: null,
  }])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download')
  const table = await screen.findByRole('table', { name: 'Queue' })
  const word = await within(table).findByText('Verifying')
  const cell = word.closest('td')!
  expect(within(cell).getByText('72%')).toBeTruthy()
  expect(within(cell).getByText('Checking articles')).toHaveClass('dl-t3')
  expect(cell.querySelector('.dl-bar > span')).toHaveStyle({ width: '72%' })
})

test('request states use the stage names; a wanted request reads Searching only while a search runs', async () => {
  const { requestLabel } = await import('./acquisition/requestModel')
  type R = Parameters<typeof requestLabel>[0]
  const r = (state: string, searching?: boolean) => ({ state, searching }) as unknown as R
  expect(requestLabel(r('pending'))).toBe('Waiting for approval')
  expect(requestLabel(r('wanted', true))).toBe('Searching')
  expect(requestLabel(r('wanted', false))).toBe('Not found yet')
  expect(requestLabel(r('wanted'))).toBe('Not found yet')
  expect(requestLabel(r('grabbed'))).toBe('Downloading')
  expect(requestLabel(r('available'))).toBe('Added')
})

test('queueStatus: a wait for the Usenet provider says when the engine tries again, with no percent and no time left', async () => {
  const { progress, queueEta, queueStatus } = await import('./acquisition/queueModel')
  type Entry = Parameters<typeof queueStatus>[0]
  const e = {
    state: 'downloading', client_name: 'kownip', client_error: null,
    live: { status: 'checking', total_bytes: 1_000_000_000, remaining_bytes: 0, eta_seconds: 120, message: null, seeding: false, step: 'Waiting for the Usenet provider', step_percent: 0 },
  } as unknown as Entry
  expect(queueStatus(e)).toBe('Verifying · Waiting for the Usenet provider · retrying in 2 min')
  expect(progress(e)).toBe('')
  expect(queueEta(e)).toBe('')
})

test('the requests table shows a series request\'s episode count and links to its search job; a film shows no count', async () => {
  cleanup()
  server = fakeServer([], [], [
    { id: 'r3', state: 'wanted', job_id: 'j1' },
    {
      id: 'r2', title: 'Ashfall', year: 2019, kind: 'episode', season: 1, state: 'wanted', job_id: 'j7', episodes_total: 12, episodes_covered: 6,
      reason: 'No release found yet for 6 of 12 episodes (E7–E12)',
    },
  ])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/requests?state=pending,wanted')
  const table = await screen.findByRole('table', { name: 'Waiting for approval, Not found yet' })
  expect(await within(table).findByText('6 of 12 episodes')).toBeTruthy()
  expect(within(table).getAllByText(/episodes$/)).toHaveLength(1)
  const link = within(table).getByRole('link', { name: 'View job for Ashfall (2019) · season 1' })
  expect(link).toHaveAttribute('href', adminPath('/jobs/j7'))
  expect(within(table).getByRole('link', { name: 'View job for The Movie (2021)' })).toHaveAttribute('href', adminPath('/jobs/j1'))
  // The pending request r1 has no job yet: no link.
  expect(within(table).getAllByRole('link', { name: /^View job/ })).toHaveLength(2)
})

test('the queue shows the title over the release name, and the episode', async () => {
  cleanup()
  const base = { client_id: 'c1', client_name: 'SAB', client_item_id: 'x', protocol: 'usenet', indexer_id: 'i1', info_hash: null, size: 1, quality: null, custom_formats: [], languages: [], state: 'downloading', message: null, created_at: T, updated_at: T, live: null, client_error: null, can_pause: false }
  server = fakeServer([], [
    { ...base, id: 'q3', guid: 'q3', release_title: 'Ashfall.S03E12.1080p', target: { kind: 'episode', library_id: 'l1', title: 'Ashfall', year: null, imdb_id: null, tmdb_id: null, season: 3, episodes: [{ number: 12, title: 'The Long Night', absolute: 60 }] } },
    { ...base, id: 'q4', guid: 'q4', release_title: 'The.Movie.2021.1080p', target: { kind: 'movie', library_id: 'l1', title: 'The Movie', year: 2021 } },
  ])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download')
  const table = await screen.findByRole('table', { name: 'Queue' })
  const show = await within(table).findByText('Ashfall')
  const row = show.closest('tr')!
  expect(within(row).getByText('Ashfall.S03E12.1080p')).toHaveClass('dl-t2')
  expect(within(row).getByText('Ashfall.S03E12.1080p').closest('td')).toHaveAttribute('title', 'Ashfall.S03E12.1080p')
  expect(within(row).getByText('3x12', { exact: false })).toHaveTextContent('3x12 (60)')
  expect(within(row).getByText('(60)', { exact: false })).toHaveClass('dl-abs')
  expect(within(row).getByText('The Long Night')).toBeTruthy()
  expect(within(row).getByText('Not in the client')).toHaveClass('tone-muted')
  const film = within(table).getByText('The Movie (2021)').closest('tr')!
  expect(within(film).getByText('Film')).toBeTruthy()
  expect(film.querySelector('td.dl-quality')).toBeEmptyDOMElement()
  // A download with no target shows its release name alone.
  const plain = within(table).getByText('Busy.Release').closest('td')!
  expect(plain.querySelector('.dl-t2')).toBeNull()
})

test('Pause shows only where the client can pause, Resume on a paused download, and each calls moss', async () => {
  cleanup()
  const base = { client_id: 'c1', client_name: 'SAB', client_item_id: 'x', protocol: 'usenet', indexer_id: 'i1', info_hash: null, size: 1, quality: null, custom_formats: [], languages: [], target: null, state: 'downloading', message: null, created_at: T, updated_at: T, client_error: null, can_pause: true }
  const live = { total_bytes: 1_000_000_000, remaining_bytes: 400_000_000, eta_seconds: null, message: null, seeding: false }
  server = fakeServer([], [
    { ...base, id: 'q5', guid: 'q5', release_title: 'Run.Release', live: { ...live, status: 'downloading' } },
    { ...base, id: 'q6', guid: 'q6', release_title: 'Held.Release', live: { ...live, status: 'paused' } },
  ])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/download')
  const table = await screen.findByRole('table', { name: 'Queue' })
  await within(table).findByText('Run.Release')
  expect(within(table).queryByRole('button', { name: 'Pause Busy.Release' })).toBeNull()
  expect(within(table).queryByRole('button', { name: 'Resume Busy.Release' })).toBeNull()
  expect(within(table).queryByRole('button', { name: 'Resume Run.Release' })).toBeNull()
  expect(within(table).queryByRole('button', { name: 'Pause Held.Release' })).toBeNull()
  expect(within(table).getByText('Paused')).toHaveClass('tone-warning')
  fireEvent.click(within(table).getByRole('button', { name: 'Pause Run.Release' }))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/grabs/q5/pause')).toHaveLength(1))
  fireEvent.click(within(table).getByRole('button', { name: 'Resume Held.Release' }))
  await waitFor(() => expect(sent('POST', '/api/v1/admin/grabs/q6/resume')).toHaveLength(1))
  expect(within(table).getByRole('button', { name: 'Remove Held.Release' })).toBeTruthy()
})

test('?request= lists the downloads of one request, with a chip that clears the view', async () => {
  renderPage('/download?request=r1')
  const table = await screen.findByRole('table', { name: 'Downloads for The Movie (2021)' })
  await waitFor(() => expect(within(table).getByText('First.Try')).toBeTruthy())
  expect(within(table).getAllByRole('row').slice(1).map((r) => r.textContent)).toEqual([
    expect.stringContaining('Busy.Release'), expect.stringContaining('First.Try'),
  ])
  expect(within(table).getByRole('button', { name: 'Remove Busy.Release' })).toBeTruthy()
  expect(within(table).queryByRole('button', { name: 'Remove First.Try' })).toBeNull()
  expect(server.fetcher.mock.calls.some(([u]) => String(u).startsWith('/api/v1/admin/grabs?') && String(u).includes('request=r1'))).toBe(true)
  const clear = screen.getByRole('link', { name: 'Show the whole queue' })
  expect(clear).toHaveTextContent('×')
  fireEvent.click(clear)
  expect(await screen.findByRole('table', { name: 'Queue' })).toBeTruthy()
})

test('?grab= shows the request the grab is for and highlights the grab', async () => {
  renderPage('/download?grab=g4')
  const table = await screen.findByRole('table', { name: 'Downloads for The Movie (2021)' })
  const row = await within(table).findByText('First.Try')
  expect(row.closest('tr')).toHaveAttribute('data-selected')
  expect(within(table).getByText('Busy.Release').closest('tr')).not.toHaveAttribute('data-selected')
})

test('?grab= for a grab with no request shows that grab alone', async () => {
  renderPage('/download?grab=g8')
  const table = await screen.findByRole('table', { name: 'Download: Lone.Release' })
  expect(within(table).getByText('Lone.Release').closest('tr')).toHaveAttribute('data-selected')
})

test('the requests table links a request that has a grab to its downloads', async () => {
  cleanup()
  server = fakeServer([], [], [{ id: 'r2', title: 'Ashfall', year: 2019, kind: 'episode', season: 1, state: 'grabbed', grab_id: 'q1' }])
  vi.stubGlobal('fetch', server.fetcher)
  renderPage('/requests?state=wanted,grabbed')
  const table = await screen.findByRole('table', { name: 'In progress' })
  const link = await within(table).findByRole('link', { name: 'View downloads for Ashfall (2019) · season 1' })
  expect(link).toHaveAttribute('href', adminPath('/download?request=r2'))
  expect(within(table).getAllByRole('link', { name: /^View downloads/ })).toHaveLength(1)
})

describe('a client that library files stream from', () => {
  const news = { id: 'c3', name: 'News', kind: 'usenet', host: 'news.example', port: 563, username: 'me', use_tls: true }
  const some: Dependents = { files: 5, episodes: 4, movies: 1, open_grabs: 2 }
  const DEPS = '/api/v1/admin/download-clients/c3/dependents'
  const CLIENT = '/api/v1/admin/download-clients/c3'
  const serve = (opts: { dependents?: Dependents; conflict?: Dependents }) => {
    server = fakeServer([news], [], [], opts)
    vi.stubGlobal('fetch', server.fetcher)
  }
  const edit = async () => {
    renderPage('/download/clients')
    const list = await screen.findByRole('list', { name: 'Download Clients' })
    fireEvent.click(within(list).getByRole('button', { name: 'Edit News' }))
    return within(await screen.findByRole('dialog', { name: 'Edit News' }))
  }
  const ask = async (title: string) => within(await screen.findByRole('alertdialog', { name: title }))
  const urls = (method: string) => server.calls.filter((c) => c.method === method && c.path === CLIENT).map((c) => c.url.replace(CLIENT, ''))

  test.each([['Keep', 'keep'], ['Re-download', 'redownload']] as const)('delete: shows the counts; %s sends dependents=%s', async (button, choice) => {
    serve({ dependents: some })
    const panel = await edit()
    fireEvent.click(panel.getByRole('button', { name: 'Delete' }))
    const dialog = await ask('Delete News?')
    expect(sent('GET', DEPS)).toHaveLength(1)
    expect(dialog.getByText('4 episodes and 1 film stream from this client.')).toBeTruthy()
    expect(dialog.getByText(/2 downloads in this client are not finished/)).toBeTruthy()
    fireEvent.click(dialog.getByRole('button', { name: button }))
    await waitFor(() => expect(urls('DELETE')).toEqual([`?dependents=${choice}`]))
  })

  test.each([['Keep', 'keep'], ['Re-download', 'redownload']] as const)('a save that changes the provider: shows the counts; %s sends dependents=%s', async (button, choice) => {
    serve({ dependents: { ...some, open_grabs: 0 } })
    const panel = await edit()
    fireEvent.change(panel.getByLabelText('Host'), { target: { value: 'other.example' } })
    fireEvent.click(panel.getByRole('button', { name: 'Save' }))
    const dialog = await ask('Save News?')
    expect(dialog.getByText('4 episodes and 1 film stream from this client.')).toBeTruthy()
    expect(dialog.queryByText(/not finished/)).toBeNull()
    expect(urls('PUT')).toEqual([])
    fireEvent.click(dialog.getByRole('button', { name: button }))
    await waitFor(() => expect(urls('PUT')).toEqual([`?dependents=${choice}`]))
    expect(sent('PUT', CLIENT)[0]!.body).toMatchObject({ host: 'other.example' })
  })

  test('Cancel sends nothing', async () => {
    serve({ dependents: some })
    const panel = await edit()
    fireEvent.click(panel.getByRole('button', { name: 'Delete' }))
    fireEvent.click((await ask('Delete News?')).getByRole('button', { name: 'Cancel' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog', { name: 'Delete News?' })).toBeNull())
    expect(urls('DELETE')).toEqual([])
  })

  test('with no dependents a delete is the plain confirm, and sends no choice', async () => {
    serve({})
    const panel = await edit()
    fireEvent.click(panel.getByRole('button', { name: 'Delete' }))
    const dialog = await ask('Delete News?')
    expect(dialog.queryByText(/stream from this client/)).toBeNull()
    expect(dialog.queryByRole('button', { name: 'Re-download' })).toBeNull()
    fireEvent.click(dialog.getByRole('button', { name: 'Delete' }))
    await waitFor(() => expect(urls('DELETE')).toEqual(['']))
  })

  test('with no dependents a provider change saves at once; a change that keeps the provider does not ask', async () => {
    serve({})
    let panel = await edit()
    fireEvent.change(panel.getByLabelText('User name'), { target: { value: 'you' } })
    fireEvent.click(panel.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(urls('PUT')).toEqual(['']))
    expect(sent('GET', DEPS)).toHaveLength(1)
    expect(screen.queryByRole('alertdialog')).toBeNull()

    cleanup()
    serve({ dependents: some })
    panel = await edit()
    fireEvent.change(panel.getByLabelText('Connections'), { target: { value: '20' } })
    fireEvent.click(panel.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(urls('PUT')).toEqual(['']))
    expect(sent('GET', DEPS)).toHaveLength(0)
  })

  test('only open downloads: the delete confirm says so and sends keep', async () => {
    serve({ dependents: { ...NO_DEPENDENTS, open_grabs: 1 } })
    const panel = await edit()
    fireEvent.click(panel.getByRole('button', { name: 'Delete' }))
    const dialog = await ask('Delete News?')
    expect(dialog.getByText('1 download in this client is not finished. It stays in the queue with no client.')).toBeTruthy()
    fireEvent.click(dialog.getByRole('button', { name: 'Delete' }))
    await waitFor(() => expect(urls('DELETE')).toEqual(['?dependents=keep']))
  })

  test('a 409 after the check (files came in between) asks with its counts, then sends the choice', async () => {
    serve({ conflict: { files: 2, episodes: 0, movies: 2, open_grabs: 0 } })
    const panel = await edit()
    fireEvent.click(panel.getByRole('button', { name: 'Delete' }))
    fireEvent.click((await ask('Delete News?')).getByRole('button', { name: 'Delete' }))
    await waitFor(() => expect(urls('DELETE')).toEqual(['']))
    const dialog = await ask('Delete News?')
    expect(await dialog.findByText('2 films stream from this client.')).toBeTruthy()
    fireEvent.click(dialog.getByRole('button', { name: 'Re-download' }))
    await waitFor(() => expect(urls('DELETE')).toEqual(['', '?dependents=redownload']))
  })

  test('a save refused with 409 asks with its counts, then sends the choice', async () => {
    serve({ conflict: { files: 1, episodes: 1, movies: 0, open_grabs: 0 } })
    const panel = await edit()
    fireEvent.change(panel.getByLabelText('Connections'), { target: { value: '20' } })
    fireEvent.click(panel.getByRole('button', { name: 'Save' }))
    const dialog = await ask('Save News?')
    expect(await dialog.findByText('1 episode streams from this client.')).toBeTruthy()
    fireEvent.click(dialog.getByRole('button', { name: 'Keep' }))
    await waitFor(() => expect(urls('PUT')).toEqual(['', '?dependents=keep']))
  })
})
