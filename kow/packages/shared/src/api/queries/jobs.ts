import { queryOptions, skipToken, useQuery } from '@tanstack/react-query'
import { api } from '../client'
import type { components } from '../schema'

/* Keys of the job-shaped answers. The admin portal reads them. They live here because the viewer's scan button and
   `changed.ts` name them too, and the viewer must not import the portal. */

export const jobsKeys = { all: ['jobs'] as const }
export const jobKeys = { all: ['job'] as const, one: (id: string | undefined) => ['job', id] as const }
export const jobTaskKeys = {
  all: ['job-tasks'] as const,
  list: (jobId: string | undefined, state: string) => ['job-tasks', jobId, state] as const,
}
/** One task by id. A task's changes come as changes of its job. */
export const taskKeys = { all: ['task'] as const, one: (id: string | undefined) => ['task', id] as const }
export const scanKeys = { all: ['scan'] as const, library: (libraryId: string) => ['scan', libraryId] as const }
export const queueKeys = { all: ['queue'] as const }
export const dashboardKeys = { all: ['dashboard'] as const }

export type Job = components['schemas']['Job']
/** A start route's answer: the job, plus whether an active job of the same kind and key was raised instead. */
export type JobStarted = components['schemas']['JobStarted']

/** A job that is still going to change: queued, running or paused. */
export const isActiveState = (state: string | undefined) => state === 'queued' || state === 'running' || state === 'paused'

/** One job by id. An id of `undefined` gives a query that does not run. The admin job page and the title page's search
    follow the same entry. */
export const jobQuery = (id: string | undefined) =>
  queryOptions({
    queryKey: jobKeys.one(id),
    queryFn: id === undefined ? skipToken : () => api.get('/api/v1/jobs/{id}', { path: { id } }),
  })

/** `refetchInterval` for a job: every `intervalMs` while it is active, never once it has ended. */
export const pollActiveJob = (intervalMs: number | false) =>
  (query: { state: { data: Job | undefined } }) => (isActiveState(query.state.data?.state) ? intervalMs : false)

/** One job by id, read every `intervalMs` while it is queued, running or paused and left alone once it ends. */
export function useJob(id: string | undefined, intervalMs: number | false) {
  return useQuery({ ...jobQuery(id), refetchInterval: pollActiveJob(intervalMs) })
}
