import { queryOptions, skipToken, useQueryClient, useQuery, useMutation } from '@tanstack/react-query'
import { POLL, api, dashboardKeys, jobKeys, jobTaskKeys, jobsKeys, queueKeys, taskKeys, useJob as useSharedJob, useToast, type Job, type JobStarted, type ApiAnswer, type components } from '@kow/shared'
import { jobsChanged } from '../../../changed'
import { scanLibrary, refreshLibraryMetadata } from '../../../queries/libraries'
import { useStreamLive } from '../../../events/EventStream'
import { useRefreshInterval } from '../../prefs'
import { startedToast, invalidateLibraryData, mutationMessage, bulkAll, invalidateBatch } from '../jobActions'

export type { Job, JobStarted }
export type JobLogEntry = components['schemas']['JobLogEntry']
export type Task = components['schemas']['Task']
export type TaskState = Task['state']
export type Priority = Job['priority']
export type Queue = components['schemas']['Queue']
export type QueueLane = Queue['lanes'][number]
export type Dashboard = components['schemas']['Dashboard']
export type LibraryCounts = NonNullable<Dashboard['library_counts']>[number]

/** Rebuilds the search index: a job of kind `reindex`, key `search`. */
const reindexSearch = () => api.post('/api/v1/admin/search/reindex')
const cancelJob = (id: string) => api.post('/api/v1/jobs/{id}/cancel', { path: { id } })
/** "Run now": raises a queued, running or paused job to `requested`. Only ever raises. */
const promoteJob = (id: string) => api.post('/api/v1/jobs/{id}/promote', { path: { id }, body: { priority: 'requested' } })
/** Puts a failed task back in the queue at `requested`, attempts reset. */
const retryTask = (id: string) => api.post('/api/v1/tasks/{id}/retry', { path: { id } })

/* An id of `undefined` gives a query that does not run. Each hook adds its own `refetchInterval`. */

export const jobsQuery = () => queryOptions({ queryKey: jobsKeys.all, queryFn: () => api.get('/api/v1/jobs') })

/** A job's stored tasks in one state; moss deletes a task that succeeded, so `failed` is the useful one. */
export const jobTasksQuery = (jobId: string | undefined, state: TaskState) =>
  queryOptions({
    queryKey: jobTaskKeys.list(jobId, state),
    queryFn: jobId === undefined ? skipToken : () => api.get('/api/v1/jobs/{id}/tasks', { path: { id: jobId }, query: { state, limit: 100 } }),
  })

export const taskQuery = (id: string | undefined) =>
  queryOptions({ queryKey: taskKeys.one(id), queryFn: id === undefined ? skipToken : () => api.get('/api/v1/tasks/{id}', { path: { id } }) })

/** The scheduler's lanes (used and size) and the tasks waiting at each priority. */
export const schedulerQueueQuery = () => queryOptions({ queryKey: queueKeys.all, queryFn: () => api.get('/api/v1/admin/queue') })

/** Everything the dashboard shows, in one call, with the last 10 jobs and events. Failed sections are named in `unavailable`. */
export const dashboardQuery = () =>
  queryOptions({ queryKey: dashboardKeys.all, queryFn: () => api.get('/api/v1/admin/dashboard', { query: { jobs: 10, activity: 0, watching: 10 } }) })

/** A job's log ring, oldest first. `limit` is moss's maximum (500); a job's log is bounded by it. */
const jobLogsQuery = (id: string | undefined, running: boolean) =>
  queryOptions({
    queryKey: ['job-logs', id, running],
    queryFn: id === undefined ? skipToken : () => api.get('/api/v1/jobs/{id}/logs', { path: { id }, query: { after: 0, limit: 500 } }),
    // A job that runs again can stop within the fresh time of the log it left: always read the log when the key changes.
    staleTime: 0,
  })

/** The refresh interval while the event stream does not tell of job changes, else `false`: a change then refetches. */
function useJobPolling(): number | false {
  const refresh = useRefreshInterval()
  return useStreamLive('job') ? false : refresh
}

export function useJobs() {
  return useQuery({ ...jobsQuery(), refetchInterval: useJobPolling() })
}

/** One job by id. While the stream is down it is polled at the refresh interval while it is active, and left alone once it
    ends. */
export function useJob(jobId: string | undefined) {
  return useSharedJob(jobId, useJobPolling())
}

/** One job's log. It refetches while the job runs, and once more when it stops, so the last lines land. */
export function useJobLogs(jobId: string | undefined, running: boolean) {
  return useQuery({
    ...jobLogsQuery(jobId, running),
    refetchInterval: running ? POLL.live : false,
  })
}

export function useDashboard() {
  const refresh = useRefreshInterval()
  return useQuery({ ...dashboardQuery(), refetchInterval: refresh })
}

/** "Re-run job": starts the same work again. A scan or metadata job goes back to its library (`key`), a reindex
    to the search index. moss answers with a new job, or raises the one already active (`promoted`). */
export function useRerunJob() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: (job: Pick<Job, 'kind' | 'key'>) =>
      job.kind === 'scan' ? scanLibrary(job.key) : job.kind === 'metadata' ? refreshLibraryMetadata(job.key) : reindexSearch(),
    onSuccess: (started, job) => {
      toast(startedToast(job.kind === 'scan' ? 'Scan started.' : job.kind === 'metadata' ? 'Metadata refresh started.' : 'Search reindex started.', started))
      if (job.kind === 'reindex') void queryClient.invalidateQueries({ queryKey: jobsKeys.all })
      else invalidateLibraryData(queryClient, job.key)
    },
    onError: (error) => toast(mutationMessage(error, 'scan')),
  })
}

export function useCancelJob() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: cancelJob,
    onSuccess: (job) => {
      toast('Job canceled.')
      invalidateLibraryData(queryClient, job.key)
    },
    onError: (error) => toast(mutationMessage(error, 'cancel')),
  })
}

/** Cancel every job in the list that is still running; one that already stopped does not stop the rest. */
export function useCancelJobs() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: (ids: string[]) => bulkAll(ids, cancelJob),
    onSuccess: (outcome) => {
      const jobs = (n: number) => `${n} ${n === 1 ? 'job' : 'jobs'}`
      toast(
        outcome.failed.length
          ? `Canceled ${jobs(outcome.ok.length)}. ${jobs(outcome.failed.length)} had already stopped.`
          : `Canceled ${jobs(outcome.ok.length)}.`,
      )
      invalidateBatch(queryClient, [])
    },
    onError: (error) => toast(mutationMessage(error, 'cancel')),
  })
}

/** A job's failed tasks (the only ones moss keeps). While the stream is down, polled while the job is active. */
export function useJobTasks(jobId: string | undefined, active: boolean, state: TaskState = 'failed') {
  const refresh = useJobPolling()
  return useQuery({
    ...jobTasksQuery(jobId, state),
    refetchInterval: active ? refresh : false,
  })
}

/** One task. moss deletes a task once it succeeds, so a 404 means it finished or never existed. */
export function useTask(taskId: string | undefined) {
  const refresh = useJobPolling()
  return useQuery({
    ...taskQuery(taskId),
    refetchInterval: (query) => (query.state.data && query.state.data.state !== 'failed' ? refresh : false),
  })
}

/** "Run now": raise a job to `requested`. */
export function usePromoteJob() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: promoteJob,
    onSuccess: (job) => {
      toast('Moved to the front.')
      jobsChanged(queryClient)
      void queryClient.setQueryData(jobKeys.one(job.id), job)
      void queryClient.invalidateQueries({ queryKey: jobsKeys.all })
      void queryClient.invalidateQueries({ queryKey: queueKeys.all })
    },
    onError: (error) => toast(mutationMessage(error, 'promote')),
  })
}

/** Retry a failed task at `requested`; its job's counters and task list refetch. */
export function useRetryTask() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: retryTask,
    onSuccess: (task) => {
      toast('Task queued again.')
      jobsChanged(queryClient)
      void queryClient.invalidateQueries({ queryKey: jobTaskKeys.all })
      void queryClient.invalidateQueries({ queryKey: taskKeys.one(task.id) })
      void queryClient.invalidateQueries({ queryKey: ['library-files'] })
      void queryClient.invalidateQueries({ queryKey: jobKeys.all })
      void queryClient.invalidateQueries({ queryKey: queueKeys.all })
    },
    onError: (error) => toast(mutationMessage(error, 'retry')),
  })
}

/** The scheduler's lanes and queue depth, polled. */
export function useSchedulerQueue(enabled = true) {
  const refresh = useRefreshInterval()
  return useQuery({ ...schedulerQueueQuery(), refetchInterval: refresh, enabled })
}

export type Schedule = components['schemas']['Schedule']
export type Schedules = ApiAnswer<'get', '/api/v1/admin/schedules'>
export type ScheduleRun = ApiAnswer<'post', '/api/v1/admin/schedules/{id}/run'>

export const schedulesKey = ['schedules'] as const
/** Every timer the server runs, and one scan for each library, with when each ran and runs next. */
export const schedulesQuery = () => queryOptions({ queryKey: schedulesKey, queryFn: () => api.get('/api/v1/admin/schedules') })

export function useSchedules() {
  const refresh = useRefreshInterval()
  return useQuery({ ...schedulesQuery(), refetchInterval: refresh })
}

/** When a library's own scan runs next: null when none is planned (a manual schedule) or the list holds no scan for
    it. It reads the one schedule list, so every library's card shares a single request. */
export function useLibraryNextScan(libraryId: string) {
  const refresh = useRefreshInterval()
  return useQuery({
    ...schedulesQuery(),
    refetchInterval: refresh,
    select: (list) => list.items.find((item) => item.scope === 'library' && (item.library_id ?? item.id) === libraryId)?.next_run ?? null,
  })
}

/** "Run now" on a schedule: starts its job at `requested`, or raises the one that is already active.
    The jobs list, the queue and the schedules (their last run) are read again. */
export function useRunSchedule() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => api.post('/api/v1/admin/schedules/{id}/run', { path: { id } }),
    onSettled: () => {
      jobsChanged(queryClient)
      void queryClient.invalidateQueries({ queryKey: jobsKeys.all })
      void queryClient.invalidateQueries({ queryKey: queueKeys.all })
      void queryClient.invalidateQueries({ queryKey: schedulesKey })
    },
  })
}
