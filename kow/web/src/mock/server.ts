/* An in-browser mock of the moss HTTP API, used only when the page is opened with ?mock (see
   install.ts). The live React code is untouched: it talks to this server through the same client
   it uses against moss, so every screen can be worked on with rich data. State is module-level and
   resetMockState() puts it back between tests.

   Progress is derived from wall time on every request (settleJobs), with no timer of its own: a
   job that has run past its duration is finished and stored once, so later polls see the result.
   The client polls every five seconds, which is why the mock job is slow (40 s for a scan, 30 s
   for a metadata refresh); the progress bar eases between those polls in the UI. */

import type { components } from '../api/schema'

type Library = components['schemas']['Library']
type Job = components['schemas']['Job']
type ScanProgress = components['schemas']['ScanProgress']
type ScanResult = components['schemas']['ScanResult']
type MetadataProgress = components['schemas']['MetadataProgress']
type MetadataResult = components['schemas']['MetadataResult']
type Dashboard = components['schemas']['Dashboard']

/** One library's dashboard counts, without the id the dashboard adds. */
interface Counts {
  movies: number
  series: number
  episodes: number
  files: number
  unprobed: number
  unmatched: number
}

interface MockState {
  libraries: Library[]
  jobs: Job[]
  counts: Record<string, Counts>
  startedAt: string
}

const ZERO: Counts = { movies: 0, series: 0, episodes: 0, files: 0, unprobed: 0, unmatched: 0 }

const MINUTE = 60_000
const HOUR = 60 * MINUTE
const DAY = 24 * HOUR

/** Wall-clock durations. Long on purpose: the live client polls every five seconds. */
const SCAN_MS = 40_000
const METADATA_MS = 30_000

const WALK_MS = 5_000
const INDEX_MS = 8_000
const PROBE_MS = 38_000

const iso = (ms: number) => new Date(ms).toISOString()

/** The one file that makes a scan of Documentaries fail, and that a new scan finds again. */
const FAILED: Record<string, ScanResult['failed']> = {
  documentaries: [
    {
      path: '/srv/media/documentaries/planets/extra-feature.mkv',
      message: 'failed to identify the file format',
    },
  ],
}

function fixtures(now: number): { libraries: Library[]; counts: Record<string, Counts> } {
  const created = iso(now - 90 * DAY)
  const library = (library: Omit<Library, 'storage_type' | 'created_at'>): Library => ({
    ...library,
    storage_type: 'local',
    created_at: created,
  })
  const libraries: Library[] = [
    library({
      id: 'movies',
      name: 'Movies',
      kind: 'movies',
      root_path: '/srv/media/movies',
      scan_interval_s: 21600,
      last_scan_at: iso(now - 3 * HOUR),
    }),
    library({
      id: 'documentaries',
      name: 'Documentaries',
      kind: 'movies',
      root_path: '/srv/media/documentaries',
      scan_interval_s: 86400,
      last_scan_at: iso(now - 26 * HOUR),
    }),
    library({
      id: 'home-videos',
      name: 'Home videos',
      kind: 'movies',
      root_path: '/srv/media/home-videos',
      scan_interval_s: 0,
    }),
    library({
      id: 'tv',
      name: 'TV shows',
      kind: 'shows',
      root_path: '/srv/media/tv',
      scan_interval_s: 43200,
      last_scan_at: iso(now - 5 * HOUR),
    }),
    library({
      id: 'anime',
      name: 'Anime',
      kind: 'shows',
      root_path: '/srv/media/anime',
      scan_interval_s: 21600,
      last_scan_at: iso(now - 9 * HOUR),
    }),
  ]
  const counts: Record<string, Counts> = {
    movies: { ...ZERO, movies: 1284, files: 1400 },
    documentaries: { ...ZERO, movies: 318, files: 340, unprobed: 2, unmatched: 5 },
    'home-videos': { ...ZERO, movies: 96, files: 96, unprobed: 14, unmatched: 96 },
    tv: { ...ZERO, series: 142, episodes: 9870, files: 9900, unmatched: 9 },
    anime: { ...ZERO, series: 88, episodes: 3120, files: 3200, unmatched: 6 },
  }
  return { libraries, counts }
}

/** A finished scan per scanned library, plus one metadata refresh, so the page has history. */
function seedJobs(libraries: Library[], counts: Record<string, Counts>): Job[] {
  const jobs: Job[] = []
  for (const lib of libraries) {
    if (!lib.last_scan_at) continue
    const finished = Date.parse(lib.last_scan_at)
    const failed = FAILED[lib.id] ?? []
    const files = counts[lib.id]?.files ?? 0
    const result: ScanResult = {
      found: files,
      added: 0,
      updated: 0,
      unchanged: Math.max(0, files - failed.length),
      restored: 0,
      removed: 0,
      purged: 0,
      failed,
    }
    jobs.push({
      id: `seed-scan-${lib.id}`,
      kind: 'scan',
      key: lib.id,
      state: failed.length ? 'failed' : 'succeeded',
      started_at: iso(finished - SCAN_MS),
      finished_at: lib.last_scan_at,
      result,
      ...(failed.length
        ? { error: `${failed.length} file${failed.length === 1 ? '' : 's'} failed` }
        : {}),
    })
  }
  const tv = libraries.find((l) => l.id === 'tv')
  if (tv) {
    const finished = Date.now() - 2 * HOUR
    jobs.push({
      id: 'seed-meta-tv',
      kind: 'metadata',
      key: tv.id,
      state: 'succeeded',
      started_at: iso(finished - METADATA_MS),
      finished_at: iso(finished),
      result: {
        matched: (counts[tv.id]?.series ?? 0) - (counts[tv.id]?.unmatched ?? 0),
        unmatched: counts[tv.id]?.unmatched ?? 0,
        skipped: 0,
        failed: 0,
        errors: [],
      } satisfies MetadataResult,
    })
  }
  return jobs.sort((a, b) => b.started_at.localeCompare(a.started_at))
}

function seeded(): MockState {
  const now = Date.now()
  const { libraries, counts } = fixtures(now)
  return { libraries, jobs: seedJobs(libraries, counts), counts, startedAt: iso(now - 5 * HOUR) }
}

let state: MockState = seeded()
let seq = 0

/** Back to the fixtures. Tests call this before and after every case. */
export function resetMockState(): void {
  seq = 0
  state = seeded()
}

const countsOf = (id: string): Counts => state.counts[id] ?? ZERO
const probeTotal = (counts: Counts) => Math.min(400, Math.max(250, counts.unprobed))
const itemsOf = (counts: Counts) => counts.movies || counts.series || 1

function jobDuration(job: Job): number {
  return job.kind === 'scan' ? SCAN_MS : METADATA_MS
}

function progressFor(job: Job, elapsed: number): ScanProgress | MetadataProgress {
  const counts = countsOf(job.key)
  if (job.kind === 'metadata') {
    const total = itemsOf(counts)
    return { done: Math.min(total, Math.round((total * elapsed) / METADATA_MS)), total }
  }
  const found = counts.files
  const toProbe = probeTotal(counts)
  if (elapsed < WALK_MS) {
    return { phase: 'walking', found: Math.round((found * elapsed) / WALK_MS), to_probe: toProbe, probed: 0 }
  }
  if (elapsed < INDEX_MS) {
    return { phase: 'indexing', found, to_probe: toProbe, probed: 0 }
  }
  if (elapsed < PROBE_MS) {
    const probed = Math.round((toProbe * (elapsed - INDEX_MS)) / (PROBE_MS - INDEX_MS))
    return { phase: 'probing', found, to_probe: toProbe, probed }
  }
  return { phase: 'cleaning', found, to_probe: toProbe, probed: toProbe }
}

function resultFor(job: Job): ScanResult | MetadataResult {
  const counts = countsOf(job.key)
  if (job.kind === 'metadata') {
    return {
      matched: Math.max(0, itemsOf(counts) - counts.unmatched),
      unmatched: counts.unmatched,
      skipped: 0,
      failed: 0,
      errors: [],
    }
  }
  const failed = FAILED[job.key] ?? []
  return {
    found: counts.files,
    added: 0,
    updated: 0,
    unchanged: Math.max(0, counts.files - failed.length),
    restored: 0,
    removed: 0,
    purged: 0,
    failed,
  }
}

function finishedJob(job: Job, at: number): Job {
  const finished_at = iso(at)
  const result = resultFor(job)
  const failed = job.kind === 'scan' ? (result as ScanResult).failed : []
  return {
    ...job,
    state: failed.length ? 'failed' : 'succeeded',
    finished_at,
    progress: undefined,
    result,
    ...(failed.length
      ? { error: `${failed.length} file${failed.length === 1 ? '' : 's'} failed` }
      : {}),
  }
}

/** Advance every running job to now: store its latest progress, or finish it once its time is up. */
function settleJobs(): void {
  const now = Date.now()
  let changed = false
  const scanned: { id: string; at: string }[] = []
  const jobs = state.jobs.map((job) => {
    if (job.state !== 'running') return job
    changed = true
    const elapsed = now - Date.parse(job.started_at)
    if (elapsed < jobDuration(job)) return { ...job, progress: progressFor(job, elapsed) }
    if (job.kind === 'scan') scanned.push({ id: job.key, at: iso(now) })
    return finishedJob(job, now)
  })
  if (!changed) return
  const libraries = scanned.length
    ? state.libraries.map((lib) => {
        const done = scanned.find((s) => s.id === lib.id)
        return done ? { ...lib, last_scan_at: done.at } : lib
      })
    : state.libraries
  state = { ...state, jobs, libraries }
}

const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })

const fail = (status: number, code: string, message: string, details?: unknown): Response =>
  json({ error: { code, message, ...(details === undefined ? {} : { details }) } }, status)

const notFound = () => fail(404, 'not_found', 'That library or job does not exist.')

const jobById = (id: string) => state.jobs.find((job) => job.id === id)

function latestJob(libraryId: string, kind: Job['kind']): Job | undefined {
  return state.jobs
    .filter((job) => job.key === libraryId && job.kind === kind)
    .sort((a, b) => b.started_at.localeCompare(a.started_at))[0]
}

function startJob(libraryId: string, kind: Job['kind']): Response {
  if (!state.libraries.some((lib) => lib.id === libraryId)) return notFound()
  const running = state.jobs.find(
    (job) => job.key === libraryId && job.kind === kind && job.state === 'running',
  )
  if (running) {
    return fail(409, 'already_running', 'A job of this kind is already running.', running)
  }
  seq += 1
  const job: Job = {
    id: `job-${seq}`,
    kind,
    key: libraryId,
    state: 'running',
    started_at: iso(Date.now()),
  }
  state = { ...state, jobs: [job, ...state.jobs] }
  return json(job, 202)
}

function validInterval(value: number): boolean {
  return value === 0 || (value >= 60 && value <= 31536000)
}

function bodyOf(init?: RequestInit): unknown {
  const raw = init?.body
  if (typeof raw !== 'string' || raw === '') return undefined
  try {
    return JSON.parse(raw)
  } catch {
    return null
  }
}

function createLibrary(init?: RequestInit): Response {
  const body = bodyOf(init)
  if (typeof body !== 'object' || body === null) {
    return fail(400, 'invalid_json', 'The request body is not a JSON object.')
  }
  const input = body as Record<string, unknown>
  const name = typeof input.name === 'string' ? input.name.trim() : ''
  const rootPath = typeof input.root_path === 'string' ? input.root_path.trim() : ''
  const kind = input.kind
  const interval = input.scan_interval_s
  if (!name || name.length > 200) {
    return fail(400, 'invalid_name', 'Keep the name between 1 and 200 characters.')
  }
  if (!rootPath.startsWith('/')) {
    return fail(400, 'invalid_root_path', 'The root path must be absolute.')
  }
  if (kind !== 'movies' && kind !== 'shows') {
    return fail(400, 'invalid_kind', 'The kind must be movies or shows.')
  }
  if (interval !== undefined && (typeof interval !== 'number' || !validInterval(interval))) {
    return fail(400, 'invalid_scan_interval', 'That scan interval is not valid.')
  }
  const taken = state.libraries.find((lib) => lib.root_path === rootPath)
  if (taken) {
    return fail(409, 'library_exists', 'Another library already uses that folder.', {
      library_id: taken.id,
    })
  }
  seq += 1
  const library: Library = {
    id: `library-${seq}`,
    name,
    kind,
    storage_type: 'local',
    root_path: rootPath,
    scan_interval_s: typeof interval === 'number' ? interval : 0,
    created_at: iso(Date.now()),
  }
  state = {
    ...state,
    libraries: [...state.libraries, library],
    counts: { ...state.counts, [library.id]: { ...ZERO } },
  }
  return json(library, 201)
}

function updateLibrary(id: string, init?: RequestInit): Response {
  const library = state.libraries.find((lib) => lib.id === id)
  if (!library) return notFound()
  const body = bodyOf(init)
  if (typeof body !== 'object' || body === null) {
    return fail(400, 'invalid_json', 'The request body is not a JSON object.')
  }
  const input = body as Record<string, unknown>
  const patch: Partial<Library> = {}
  if (input.name !== undefined) {
    const name = typeof input.name === 'string' ? input.name.trim() : ''
    if (!name || name.length > 200) {
      return fail(400, 'invalid_name', 'Keep the name between 1 and 200 characters.')
    }
    patch.name = name
  }
  if (input.scan_interval_s !== undefined) {
    const interval = input.scan_interval_s
    if (typeof interval !== 'number' || !validInterval(interval)) {
      return fail(400, 'invalid_scan_interval', 'That scan interval is not valid.')
    }
    patch.scan_interval_s = interval
  }
  const updated = { ...library, ...patch }
  state = {
    ...state,
    libraries: state.libraries.map((lib) => (lib.id === id ? updated : lib)),
  }
  return json(updated)
}

function removeLibrary(id: string): Response {
  if (!state.libraries.some((lib) => lib.id === id)) return notFound()
  if (state.jobs.some((job) => job.key === id && job.state === 'running')) {
    return fail(409, 'library_busy', 'A job is running for this library.')
  }
  const counts = { ...state.counts }
  delete counts[id]
  state = {
    ...state,
    libraries: state.libraries.filter((lib) => lib.id !== id),
    jobs: state.jobs.filter((job) => job.key !== id),
    counts,
  }
  return new Response(null, { status: 204 })
}

/** `jobs` query value: at most that many, default 20, clamped to 0–50 (API.md). */
function jobsLimit(value: string | null): number {
  if (value === null || value.trim() === '') return 20
  const n = Number(value)
  if (!Number.isFinite(n)) return 20
  return Math.min(50, Math.max(0, Math.trunc(n)))
}

function dashboard(jobs: string | null): Response {
  const now = Date.now()
  const running = state.jobs.filter((job) => job.state === 'running').length
  const recent = [...state.jobs]
    .sort((a, b) => b.started_at.localeCompare(a.started_at))
    .slice(0, jobsLimit(jobs))
  const body: Dashboard = {
    generated_at: iso(now),
    unavailable: [],
    health: { status: 'ok' },
    server: {
      version: 'mock',
      spec_version: '0.6.0',
      uptime_s: Math.floor((now - Date.parse(state.startedAt)) / 1000),
      started_at: state.startedAt,
    },
    libraries: state.libraries,
    library_counts: state.libraries.map((lib) => ({
      library_id: lib.id,
      ...countsOf(lib.id),
    })),
    jobs: { running, recent },
    activity: { dropped: 0, recent: [] },
  }
  return json(body)
}

/** The API path inside `pathname`, even when apiBase prefixes it or an origin comes with it. */
function apiPath(pathname: string): string | null {
  if (pathname === '/healthz' || pathname.endsWith('/healthz')) return '/healthz'
  const at = pathname.indexOf('/api/')
  return at >= 0 ? pathname.slice(at) : null
}

/**
 * Answer one request if it targets the moss API, or return null so the caller passes it through.
 * `url` may be relative or absolute; only the path matters here.
 */
export async function serveMock(url: string, init?: RequestInit): Promise<Response | null> {
  const href = globalThis.location?.href ?? 'http://localhost/'
  let parsed: URL
  try {
    parsed = new URL(url, href)
  } catch {
    return null
  }
  const path = apiPath(parsed.pathname)
  if (!path) return null

  settleJobs()
  const method = (init?.method ?? 'GET').toUpperCase()
  const parts = path.split('/').filter(Boolean)

  if (path === '/healthz') {
    return method === 'GET' ? json({ status: 'ok' }) : fail(405, 'method_not_allowed', 'Only GET is allowed.')
  }

  const [, , resource, id, action] = parts
  const decoded = id === undefined ? undefined : decodeURIComponent(id)

  if (resource === 'libraries' && parts.length <= 3 && decoded === undefined) {
    if (method === 'GET') return json({ items: state.libraries })
    if (method === 'POST') return createLibrary(init)
    return fail(405, 'method_not_allowed', 'Method not allowed.')
  }
  if (resource === 'libraries' && parts.length === 4 && decoded !== undefined) {
    if (method === 'GET') {
      const library = state.libraries.find((lib) => lib.id === decoded)
      return library ? json(library) : notFound()
    }
    if (method === 'PATCH') return updateLibrary(decoded, init)
    if (method === 'DELETE') return removeLibrary(decoded)
    return fail(405, 'method_not_allowed', 'Method not allowed.')
  }
  if (resource === 'libraries' && parts.length === 5 && decoded !== undefined) {
    if (action === 'scan') {
      if (method === 'GET') {
        const job = latestJob(decoded, 'scan')
        return job ? json(job) : notFound()
      }
      if (method === 'POST') return startJob(decoded, 'scan')
    }
    return fail(405, 'method_not_allowed', 'Method not allowed.')
  }
  if (resource === 'libraries' && parts.length === 6 && decoded !== undefined) {
    const [, , , , parent, leaf] = parts
    if (parent === 'metadata' && leaf === 'refresh') {
      if (method === 'GET') {
        const job = latestJob(decoded, 'metadata')
        return job ? json(job) : notFound()
      }
      if (method === 'POST') return startJob(decoded, 'metadata')
    }
    return fail(405, 'method_not_allowed', 'Method not allowed.')
  }

  if (resource === 'jobs' && parts.length === 3 && method === 'GET') {
    const items = [...state.jobs].sort((a, b) => b.started_at.localeCompare(a.started_at))
    return json({ items })
  }
  if (resource === 'jobs' && parts.length === 4 && decoded !== undefined && method === 'GET') {
    const job = jobById(decoded)
    return job ? json(job) : notFound()
  }
  if (resource === 'jobs' && parts.length === 5 && decoded !== undefined && action === 'cancel') {
    if (method !== 'POST') return fail(405, 'method_not_allowed', 'Method not allowed.')
    const job = jobById(decoded)
    if (!job) return notFound()
    if (job.state !== 'running') {
      return fail(409, 'not_running', 'That job has already stopped.')
    }
    const canceled: Job = {
      ...job,
      state: 'canceled',
      finished_at: iso(Date.now()),
      progress: undefined,
    }
    state = {
      ...state,
      jobs: state.jobs.map((entry) => (entry.id === canceled.id ? canceled : entry)),
    }
    return json(canceled)
  }

  if (resource === 'admin' && parts[3] === 'dashboard' && method === 'GET') {
    return dashboard(parsed.searchParams.get('jobs'))
  }
  if (resource === 'activity' && method === 'GET') {
    return json({ items: [], dropped: 0 })
  }

  return notFound()
}
