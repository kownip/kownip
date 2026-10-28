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
export type ActivityEvent = components['schemas']['ActivityEvent']
export type Dashboard = components['schemas']['Dashboard']
export type LibraryCounts = NonNullable<Dashboard['library_counts']>[number]

/** Non-2xx moss response. Branch on `code`, never on `message` (API.md). */
export class ApiError extends Error {
  readonly status: number
  readonly code: string
  readonly details: unknown
  constructor(status: number, code: string, message: string, details?: unknown) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.details = details
  }
}

async function request<T>(
  path: string,
  init?: { method?: 'GET' | 'POST' | 'PATCH' | 'DELETE'; body?: unknown },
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
    throw new ApiError(
      res.status,
      err?.code ?? 'unknown',
      err?.message ?? res.statusText,
      err?.details,
    )
  }
  return payload as T
}

export const getHealth = () => request<HealthResponse>('/healthz')
export const listLibraries = () => request<LibraryList>('/api/v1/libraries')
export const createLibrary = (input: LibraryCreate) =>
  request<Library>('/api/v1/libraries', { method: 'POST', body: input })
export const listJobs = () => request<JobList>('/api/v1/jobs')
export const scanLibrary = (id: string) =>
  request<Job>(`/api/v1/libraries/${encodeURIComponent(id)}/scan`, { method: 'POST' })
export const refreshLibraryMetadata = (id: string) =>
  request<Job>(`/api/v1/libraries/${encodeURIComponent(id)}/metadata/refresh`, { method: 'POST' })
export const cancelJob = (id: string) =>
  request<Job>(`/api/v1/jobs/${encodeURIComponent(id)}/cancel`, { method: 'POST' })
export const updateLibrary = (id: string, patch: LibraryPatch) =>
  request<Library>(`/api/v1/libraries/${encodeURIComponent(id)}`, { method: 'PATCH', body: patch })
export const deleteLibrary = (id: string) =>
  request<void>(`/api/v1/libraries/${encodeURIComponent(id)}`, { method: 'DELETE' })
export const getDashboard = (q: { jobs: number; activity: number }) =>
  request<Dashboard>(`/api/v1/admin/dashboard?jobs=${q.jobs}&activity=${q.activity}`)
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
