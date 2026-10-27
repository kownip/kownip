import {
  getHealth,
  listActivity,
  listJobs,
  listLibraries,
  type ActivityList,
  type HealthResponse,
  type JobList,
  type LibraryList,
} from './client'

/** One source of the dashboard: its data, or the error that stopped it. */
export type Part<T> = { ok: true; data: T } | { ok: false; error: unknown }

export interface Dashboard {
  health: Part<HealthResponse>
  libraries: Part<LibraryList>
  jobs: Part<JobList>
  activity: Part<ActivityList>
}

async function part<T>(call: () => Promise<T>): Promise<Part<T>> {
  try {
    return { ok: true, data: await call() }
  } catch (error) {
    return { ok: false, error }
  }
}

/**
 * Everything the dashboard shows, read-only. One source failing does not hide the others.
 * When moss ships GET /api/v1/admin/dashboard, only this function changes (API.md).
 */
export async function getDashboard(): Promise<Dashboard> {
  const [health, libraries, jobs, activity] = await Promise.all([
    part(getHealth),
    part(listLibraries),
    part(listJobs),
    part(() => listActivity()),
  ])
  return { health, libraries, jobs, activity }
}
