import { useSyncExternalStore } from 'react'

/* Mock data for the Libraries redesign. moss has no counts, sizes, a queued job state or global
   settings yet (see API.md), so every field here is local to the browser and nothing is sent to
   moss. The store is plain module state: React only enters through useMockStore(). */

export type LibraryKind = 'movies' | 'shows'
export type JobKind = 'scan' | 'metadata'
export type JobState = 'queued' | 'running' | 'succeeded' | 'failed' | 'canceled'
/** What the State column shows, derived from a library and its jobs. */
export type LibraryState = 'scanned' | 'new' | 'queued' | 'scanning' | 'matching' | 'failed' | 'canceled'

export interface FailedFile {
  path: string
  message: string
}

export interface LibraryCounts {
  /** Movies libraries. */
  items?: number
  /** Shows libraries. */
  series?: number
  seasons?: number
  episodes?: number
}

export interface MockLibrary {
  id: string
  name: string
  kind: LibraryKind
  rootPath: string
  /** 0 means manual scans only, like moss. */
  scanIntervalS: number
  lastScanAt?: string
  counts: LibraryCounts
  sizeBytes: number
  unmatched: number
  notProbed: number
  failed: FailedFile[]
}

export type JobProgress =
  | { phase: 'walking'; found: number }
  | { phase: 'probing'; found: number; probed: number; toProbe: number }
  | { phase: 'metadata'; done: number; total: number }

export interface MockJob {
  id: string
  libraryId: string
  kind: JobKind
  state: JobState
  progress?: JobProgress
  createdAt: string
  startedAt?: string
  finishedAt?: string
  error?: string
}

export interface MockSettings {
  defaultScanIntervalS: number
  scanOnStartup: boolean
  periodicMetadataRefresh: boolean
  metadataLanguage: 'en-US' | 'fr-FR' | 'ja-JP'
  probeConcurrency: number
  imageCacheMb: number
  deleteMissingDays: number
  unmatchedItems: 'leave' | 'hide'
  notifyOnFailedFiles: boolean
  showSpecials: boolean
}

export interface MockState {
  libraries: MockLibrary[]
  /** Oldest first. */
  jobs: MockJob[]
  settings: MockSettings
}

export const INTERVAL_OPTIONS: [number, string][] = [
  [0, 'Manual'],
  [3600, '1 h'],
  [21600, '6 h'],
  [43200, '12 h'],
  [86400, '24 h'],
]

export const LANGUAGE_OPTIONS = ['en-US', 'fr-FR', 'ja-JP'] as const

export const UNMATCHED_OPTIONS: [MockSettings['unmatchedItems'], string][] = [
  ['leave', 'Leave in place'],
  ['hide', 'Hide from lists'],
]

const GB = 1024 ** 3
const TB = GB * 1024
const SIZE_UNITS = ['KB', 'MB', 'GB', 'TB'] as const

const hoursAgo = (hours: number) => new Date(Date.now() - hours * 36e5).toISOString()

/** Sizes as KB/MB/GB/TB, one decimal from GB up. */
export function formatSize(bytes: number): string {
  let value = bytes / 1024
  let unit = 0
  while (value >= 1024 && unit < SIZE_UNITS.length - 1) {
    value /= 1024
    unit += 1
  }
  return `${value.toFixed(unit >= 2 ? 1 : 0)} ${SIZE_UNITS[unit] ?? 'TB'}`
}

const DEFAULT_SETTINGS: MockSettings = {
  defaultScanIntervalS: 21600,
  scanOnStartup: true,
  periodicMetadataRefresh: false,
  metadataLanguage: 'en-US',
  probeConcurrency: 4,
  imageCacheMb: 512,
  deleteMissingDays: 0,
  unmatchedItems: 'leave',
  notifyOnFailedFiles: true,
  showSpecials: true,
}

function fixtureLibraries(): MockLibrary[] {
  return [
    {
      id: 'movies',
      name: 'Movies',
      kind: 'movies',
      rootPath: '/srv/media/movies',
      scanIntervalS: 21600,
      lastScanAt: hoursAgo(3),
      counts: { items: 1284 },
      sizeBytes: 4.1 * TB,
      unmatched: 0,
      notProbed: 0,
      failed: [],
    },
    {
      id: 'documentaries',
      name: 'Documentaries',
      kind: 'movies',
      rootPath: '/srv/media/documentaries',
      scanIntervalS: 86400,
      lastScanAt: hoursAgo(26),
      counts: { items: 318 },
      sizeBytes: 1.1 * TB,
      unmatched: 5,
      notProbed: 2,
      failed: [
        {
          path: '/srv/media/documentaries/planets/extra-feature.mkv',
          message: 'failed to identify the file format',
        },
      ],
    },
    {
      id: 'home-videos',
      name: 'Home videos',
      kind: 'movies',
      rootPath: '/srv/media/home-videos',
      scanIntervalS: 0,
      counts: { items: 96 },
      sizeBytes: 380 * GB,
      unmatched: 96,
      notProbed: 14,
      failed: [],
    },
    {
      id: 'tv',
      name: 'TV shows',
      kind: 'shows',
      rootPath: '/srv/media/tv',
      scanIntervalS: 43200,
      lastScanAt: hoursAgo(5),
      counts: { series: 142, seasons: 611, episodes: 9870 },
      sizeBytes: 18.4 * TB,
      unmatched: 9,
      notProbed: 0,
      failed: [],
    },
    {
      id: 'anime',
      name: 'Anime',
      kind: 'shows',
      rootPath: '/srv/media/anime',
      scanIntervalS: 21600,
      lastScanAt: hoursAgo(9),
      counts: { series: 88, seasons: 240, episodes: 3120 },
      sizeBytes: 2.2 * TB,
      unmatched: 6,
      notProbed: 0,
      failed: [],
    },
  ]
}

/** A finished scan per scanned library, plus one metadata refresh, so the drawer has history. */
function seedJobs(libs: MockLibrary[]): MockJob[] {
  const jobs: MockJob[] = []
  for (const lib of libs) {
    if (!lib.lastScanAt) continue
    const finished = Date.parse(lib.lastScanAt)
    const failed = lib.failed.length > 0
    jobs.push({
      id: `seed-scan-${lib.id}`,
      libraryId: lib.id,
      kind: 'scan',
      state: failed ? 'failed' : 'succeeded',
      createdAt: new Date(finished - 6e4).toISOString(),
      startedAt: new Date(finished - 6e4).toISOString(),
      finishedAt: lib.lastScanAt,
      error: failed ? `${lib.failed.length} file failed` : undefined,
    })
  }
  const tv = libs.find((l) => l.id === 'tv')
  if (tv?.lastScanAt) {
    jobs.push({
      id: 'seed-meta-tv',
      libraryId: tv.id,
      kind: 'metadata',
      state: 'succeeded',
      createdAt: hoursAgo(2),
      startedAt: hoursAgo(2),
      finishedAt: hoursAgo(1.95),
    })
  }
  return jobs.sort((a, b) => (a.createdAt < b.createdAt ? -1 : 1))
}

function createInitialState(): MockState {
  const libraries = fixtureLibraries()
  return { libraries, jobs: seedJobs(libraries), settings: { ...DEFAULT_SETTINGS } }
}

let state: MockState = createInitialState()
let jobSeq = 0
let timer: ReturnType<typeof setInterval> | undefined

const listeners = new Set<() => void>()

function notify() {
  for (const listener of listeners) listener()
}

function setState(next: MockState) {
  state = next
  notify()
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

export function getMockStore(): MockState {
  return state
}

/** The one React entry point: the current snapshot, re-rendered on every store change. */
export function useMockStore(): MockState {
  return useSyncExternalStore(subscribe, getMockStore, getMockStore)
}

export function activeJob(libraryId: string, jobs: MockJob[]): MockJob | undefined {
  return jobs.find(
    (j) => j.libraryId === libraryId && (j.state === 'running' || j.state === 'queued'),
  )
}

/** A library's jobs, newest first. */
export function libraryJobs(libraryId: string, jobs: MockJob[]): MockJob[] {
  return jobs
    .filter((j) => j.libraryId === libraryId)
    .sort((a, b) => (a.createdAt < b.createdAt ? 1 : -1))
}

export function libraryState(lib: MockLibrary, jobs: MockJob[]): LibraryState {
  const active = activeJob(lib.id, jobs)
  if (active?.state === 'running') return active.kind === 'metadata' ? 'matching' : 'scanning'
  if (active) return 'queued'
  if (lib.failed.length > 0) return 'failed'
  if (lib.lastScanAt) return 'scanned'
  if (libraryJobs(lib.id, jobs)[0]?.state === 'canceled') return 'canceled'
  return 'new'
}

/* Progress simulation. One runner for the whole mock: a single interval drives whichever job is
   running, so a second request waits in queued. Timing comes from startedAt, so fake timers and
   batched intervals both land on the same steps. */

const STEP_MS = 120
const WALK_STEPS = 8
const PROBE_STEPS = 8
const METADATA_STEPS = 8

const totalOf = (lib: MockLibrary) => lib.counts.items ?? lib.counts.episodes ?? 1
const probeTotal = (lib: MockLibrary) => Math.max(4, lib.notProbed || Math.round(totalOf(lib) / 8))

function patchJob(id: string, patch: Partial<MockJob>) {
  setState({
    ...state,
    jobs: state.jobs.map((j) => (j.id === id ? { ...j, ...patch } : j)),
  })
}

function stopIfIdle() {
  if (!state.jobs.some((j) => j.state === 'queued' || j.state === 'running')) {
    if (timer !== undefined) clearInterval(timer)
    timer = undefined
  }
}

function finish(job: MockJob, lib: MockLibrary) {
  const at = new Date().toISOString()
  const scan = job.kind === 'scan'
  const failed = scan && lib.failed.length > 0
  setState({
    ...state,
    libraries: scan
      ? state.libraries.map((l) => (l.id === lib.id ? { ...l, lastScanAt: at } : l))
      : state.libraries,
    jobs: state.jobs.map((j) =>
      j.id === job.id
        ? {
            ...j,
            state: failed ? 'failed' : 'succeeded',
            progress: undefined,
            finishedAt: at,
            error: failed
              ? `${lib.failed.length} file${lib.failed.length === 1 ? '' : 's'} failed`
              : undefined,
          }
        : j,
    ),
  })
}

function advance(job: MockJob, lib: MockLibrary) {
  const started = job.startedAt ? Date.parse(job.startedAt) : Date.now()
  const step = Math.max(0, Math.floor((Date.now() - started) / STEP_MS))

  if (job.kind === 'metadata') {
    const total = totalOf(lib)
    if (step >= METADATA_STEPS) return finish(job, lib)
    const done = Math.ceil(total * Math.min(1, (step + 1) / METADATA_STEPS))
    return patchJob(job.id, { progress: { phase: 'metadata', done, total } })
  }

  const found = totalOf(lib)
  if (step < WALK_STEPS) {
    const seen = Math.ceil(found * Math.min(1, (step + 1) / WALK_STEPS))
    return patchJob(job.id, { progress: { phase: 'walking', found: seen } })
  }
  const toProbe = probeTotal(lib)
  if (step < WALK_STEPS + PROBE_STEPS) {
    const probed = Math.ceil(toProbe * Math.min(1, (step - WALK_STEPS + 1) / PROBE_STEPS))
    return patchJob(job.id, { progress: { phase: 'probing', found, probed, toProbe } })
  }
  finish(job, lib)
}

function tick() {
  const running = state.jobs.find((j) => j.state === 'running')
  if (!running) {
    const next = state.jobs.find((j) => j.state === 'queued')
    if (!next) {
      stopIfIdle()
      return
    }
    const at = new Date().toISOString()
    setState({
      ...state,
      jobs: state.jobs.map((j) => (j.id === next.id ? { ...j, state: 'running', startedAt: at } : j)),
    })
    return
  }
  const lib = state.libraries.find((l) => l.id === running.libraryId)
  if (!lib) {
    patchJob(running.id, { state: 'canceled', finishedAt: new Date().toISOString() })
  } else {
    advance(running, lib)
  }
  stopIfIdle()
}

function startRunner() {
  if (timer === undefined) timer = setInterval(tick, STEP_MS)
}

function enqueue(libraryId: string, kind: JobKind) {
  if (!state.libraries.some((l) => l.id === libraryId)) return
  const active = activeJob(libraryId, state.jobs)
  if (active?.kind === kind) return
  jobSeq += 1
  const job: MockJob = {
    id: `job-${jobSeq}`,
    libraryId,
    kind,
    state: 'queued',
    createdAt: new Date().toISOString(),
  }
  setState({ ...state, jobs: [...state.jobs, job] })
  startRunner()
}

export function scanLibrary(id: string) {
  enqueue(id, 'scan')
}

export function refreshMetadata(id: string) {
  enqueue(id, 'metadata')
}

export function scanAll() {
  for (const lib of state.libraries) enqueue(lib.id, 'scan')
}

export function cancelJob(id: string) {
  const job = state.jobs.find((j) => j.id === id)
  if (!job || (job.state !== 'running' && job.state !== 'queued')) return
  patchJob(id, { state: 'canceled', finishedAt: new Date().toISOString(), progress: undefined })
  stopIfIdle()
}

export type LibraryPatch = Partial<Pick<MockLibrary, 'name' | 'kind' | 'rootPath' | 'scanIntervalS'>>

export function updateLibrary(id: string, patch: LibraryPatch) {
  setState({
    ...state,
    libraries: state.libraries.map((l) => (l.id === id ? { ...l, ...patch } : l)),
  })
}

export function removeLibrary(id: string) {
  setState({
    ...state,
    libraries: state.libraries.filter((l) => l.id !== id),
    jobs: state.jobs.filter((j) => j.libraryId !== id),
  })
  stopIfIdle()
}

export function setSetting<K extends keyof MockSettings>(key: K, value: MockSettings[K]) {
  setState({ ...state, settings: { ...state.settings, [key]: value } })
}

/** Back to the fixtures, with the runner stopped. Tests call this before and after each case. */
export function resetMockStore() {
  if (timer !== undefined) clearInterval(timer)
  timer = undefined
  jobSeq = 0
  setState(createInitialState())
}
