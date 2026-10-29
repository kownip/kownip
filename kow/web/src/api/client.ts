import { getConfig } from '../config'
import type { components, paths } from './schema'

export type Library = components['schemas']['Library']
export type LibraryCreate = components['schemas']['LibraryCreate']
export type LibraryPatch = components['schemas']['LibraryPatch']

type OkJson<T> = T extends { responses: { 200: { content: { 'application/json': infer B } } } }
  ? B
  : never

export type HealthResponse = OkJson<paths['/healthz']['get']>
export type LibraryList = OkJson<paths['/api/v1/libraries']['get']>
export type JobList = OkJson<paths['/api/v1/jobs']['get']>
export type ActivityList = OkJson<paths['/api/v1/activity']['get']>
export type Job = components['schemas']['Job']
export type JobLogs = components['schemas']['JobLogs']
export type JobLogEntry = components['schemas']['JobLogEntry']
export type ActivityEvent = components['schemas']['ActivityEvent']
export type Dashboard = components['schemas']['Dashboard']
/* A library's titles (`listTitles` in moss 0.17). The pinned spec predates it and still has the separate movie and
   series lists, so the shapes are written out here from moss's api/openapi.yaml. Replace them with the generated
   types when the pin moves. */
export interface TitleBase {
  id: string
  title: string
  year?: number
  content_rating?: string
  genres: string[]
  /** A path on moss, absent until metadata has been fetched. */
  poster_url?: string
  playable: boolean
  added_at: string
}
export interface MovieTitle extends TitleBase { kind: 'movie'; runtime_s?: number }
export interface SeriesTitle extends TitleBase { kind: 'series' }
/** Movies for a `movies` library, series for a `shows` library; never mixed. */
export type Title = MovieTitle | SeriesTitle
/** One page of a library's titles: `next_cursor` is null on the last page. */
export interface TitlesPage { items: Title[]; next_cursor: string | null }
export type LibraryCounts = NonNullable<Dashboard['library_counts']>[number]

/* Server settings (`getConfig` and `patchConfig` in moss 0.16). The pinned spec predates them, so the
   shapes are written out here from moss's api/openapi.yaml. Replace these with the generated types
   when the pin moves; that move also renames the job states and makes some job fields optional. */
export type SettingType = 'integer' | 'string' | 'duration' | 'enum' | 'path' | 'secret'
export type SettingValue = number | string
export interface ServerSetting {
  key: string
  type: SettingType
  value?: SettingValue
  /** Only on secret rows: whether one is configured. */
  set?: boolean
  source: 'stored' | 'env' | 'default'
  default?: SettingValue
  writable: boolean
  restart_required: boolean
  minimum?: number
  options?: string[]
  description: string
  /** moss's own judgement (MOSS-REQUESTS.md section 13). Absent today: settingsModel.ts decides. */
  advanced?: boolean
}
export interface ServerSettings { items: ServerSetting[] }
/** Keys to change; `null` resets a key to its environment value or default. */
export type SettingsPatch = Record<string, SettingValue | null>

/** Non-2xx moss response. Branch on `code`, never on `message` (API.md). */
export class ApiError extends Error {
  readonly status: number
  readonly code: string
  readonly details: unknown
  /** Seconds to wait, from the `Retry-After` header (a 429 carries it). */
  readonly retryAfter?: number
  constructor(status: number, code: string, message: string, details?: unknown, retryAfter?: number) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.details = details
    this.retryAfter = retryAfter
  }
}

/* Called when any request is answered `unauthenticated`: the session is gone or was never there. The auth
   provider registers it so the app drops back to the login page; `login` itself answers `invalid_credentials`. */
let onUnauthenticated: (() => void) | undefined
export function setUnauthenticatedHandler(handler: (() => void) | undefined) {
  onUnauthenticated = handler
}

export async function request<T>(
  path: string,
  init?: { method?: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'; body?: unknown },
): Promise<T> {
  const body = init?.body
  const res = await fetch(`${getConfig().apiBase}${path}`, {
    method: init?.method,
    headers: {
      Accept: 'application/json',
      ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  const text = await res.text()
  let payload: unknown
  try {
    payload = text ? JSON.parse(text) : undefined
  } catch {
    payload = undefined
  }
  if (!res.ok) {
    const err = (payload as components['schemas']['Error'] | undefined)?.error
    const code = err?.code ?? 'unknown'
    if (res.status === 401 && code === 'unauthenticated') onUnauthenticated?.()
    const wait = Number(res.headers.get('Retry-After'))
    throw new ApiError(
      res.status,
      code,
      err?.message ?? res.statusText,
      err?.details,
      Number.isFinite(wait) && wait > 0 ? wait : undefined,
    )
  }
  return payload as T
}

export const getHealth = () => request<HealthResponse>('/healthz')
export const listLibraries = () => request<LibraryList>('/api/v1/libraries')
/** A library's titles, one page at a time, ordered by sort title. `q` searches titles. */
export function listTitles(library: Pick<Library, 'id'>, page: { q?: string; cursor?: string; limit?: number }) {
  const params = new URLSearchParams()
  params.set('limit', String(page.limit ?? 60))
  if (page.q) params.set('q', page.q.slice(0, 200))
  if (page.cursor) params.set('cursor', page.cursor)
  return request<TitlesPage>(`/api/v1/libraries/${encodeURIComponent(library.id)}/titles?${params}`)
}
export const createLibrary = (input: LibraryCreate) =>
  request<Library>('/api/v1/libraries', { method: 'POST', body: input })
export const listJobs = () => request<JobList>('/api/v1/jobs')
export const getJob = (id: string) => request<Job>(`/api/v1/jobs/${encodeURIComponent(id)}`)
export const scanLibrary = (id: string) =>
  request<Job>(`/api/v1/libraries/${encodeURIComponent(id)}/scan`, { method: 'POST' })
export const refreshLibraryMetadata = (id: string) =>
  request<Job>(`/api/v1/libraries/${encodeURIComponent(id)}/metadata/refresh`, { method: 'POST' })
export const cancelJob = (id: string) =>
  request<Job>(`/api/v1/jobs/${encodeURIComponent(id)}/cancel`, { method: 'POST' })
/** A job's log ring, oldest first. `limit` is moss's maximum (500); a job's log is bounded by it. */
export const getJobLogs = (id: string, q: { after?: number; limit?: number } = {}) =>
  request<JobLogs>(`/api/v1/jobs/${encodeURIComponent(id)}/logs?after=${q.after ?? 0}&limit=${q.limit ?? 500}`)
export const updateLibrary = (id: string, patch: LibraryPatch) =>
  request<Library>(`/api/v1/libraries/${encodeURIComponent(id)}`, { method: 'PATCH', body: patch })
export const deleteLibrary = (id: string) =>
  request<void>(`/api/v1/libraries/${encodeURIComponent(id)}`, { method: 'DELETE' })
export const getDashboard = (q: { jobs: number; activity: number }) =>
  request<Dashboard>(`/api/v1/admin/dashboard?jobs=${q.jobs}&activity=${q.activity}`)
export const getSettings = () => request<ServerSettings>('/api/v1/admin/config')
export const patchSettings = (patch: SettingsPatch) =>
  request<ServerSettings>('/api/v1/admin/config', { method: 'PATCH', body: patch })
export const listActivity = (limit = 20) => request<ActivityList>(`/api/v1/activity?limit=${limit}`)

/** The latest scan job for a library, or null when none has run (moss answers 404 not_found). */
export async function getLatestScan(libraryId: string): Promise<Job | null> {
  try {
    return await request<Job>(`/api/v1/libraries/${encodeURIComponent(libraryId)}/scan`)
  } catch (error) {
    if (error instanceof ApiError && error.status === 404) return null
    throw error
  }
}
