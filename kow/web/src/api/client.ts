import { getConfig } from '../config'
import type { components, paths } from './schema'

export type Library = components['schemas']['Library']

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

async function request<T>(path: string): Promise<T> {
  const res = await fetch(`${getConfig().apiBase}${path}`, {
    headers: { Accept: 'application/json' },
  })
  const text = await res.text()
  let body: unknown
  try {
    body = text ? JSON.parse(text) : undefined
  } catch {
    body = undefined
  }
  if (!res.ok) {
    const err = (body as components['schemas']['Error'] | undefined)?.error
    throw new ApiError(
      res.status,
      err?.code ?? 'unknown',
      err?.message ?? res.statusText,
      err?.details,
    )
  }
  return body as T
}

export const getHealth = () => request<HealthResponse>('/healthz')
export const listLibraries = () => request<LibraryList>('/api/v1/libraries')
export const listJobs = () => request<JobList>('/api/v1/jobs')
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
