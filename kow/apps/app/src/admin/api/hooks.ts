import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useToast, POLL, pollWhile, jobKeys, jobTaskKeys, jobsKeys, useJob as useSharedJob, queueKeys, serverInfoKeys } from '@kow/shared'
import { type Job, type TaskState, cancelJob, promoteJob, reindexSearch, retryTask, getJobLogs, getSettings, getTranscodeHardware, type TranscodeHardware, patchSettings } from './client'
import { refreshLibraryMetadata, scanLibrary } from '../../queries/libraries'
import { dashboardQuery, jobTasksQuery, jobsQuery, schedulerQueueQuery, taskKeys, taskQuery } from './queries/jobs'
import { useRefreshInterval } from '../prefs'
import { jobsChanged } from '../../changed'
import { startedToast, invalidateLibraryData, mutationMessage, bulkAll, invalidateBatch } from './jobActions'

export function useJobs() {
  const refresh = useRefreshInterval()
  return useQuery({ ...jobsQuery(), refetchInterval: refresh })
}

/** One job by id, polled at the refresh interval while it is active and left alone once it ends. */
export function useJob(jobId: string | undefined) {
  return useSharedJob(jobId, useRefreshInterval())
}

/** One job's log. It refetches while the job runs, and once more when it stops, so the last lines land. */
export function useJobLogs(jobId: string | undefined, running: boolean) {
  return useQuery({
    queryKey: ['job-logs', jobId, running],
    // A job that runs again can stop within the fresh time of the log it left: always read the log when the key changes.
    staleTime: 0,
    queryFn: () => getJobLogs(jobId ?? ''),
    enabled: jobId !== undefined,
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

/** The settings. No timer: they change only when an admin saves them, and each save refetches. */
export function useSettings() {
  return useQuery({ queryKey: ['settings'], queryFn: getSettings })
}

/** What vod's startup probe found. It keeps asking while the probe is still running (the report is empty). */
export function useTranscodeHardware(enabled = true, watching = false) {
  return useQuery({
    queryKey: ['transcode-hardware'],
    queryFn: getTranscodeHardware,
    enabled,
    refetchInterval: pollWhile<TranscodeHardware>((d) => watching || !!(d?.enabled && d.backends.length === 0), POLL.live, false),
  })
}

/** Change settings. moss answers with the whole list, which replaces the cache so every row is current. */
export function usePatchSettings() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: patchSettings,
    onSuccess: (settings, patch) => {
      // Most of what the server answers can depend on a setting, so each screen reads its answers again when it opens.
      void queryClient.invalidateQueries({ refetchType: 'none' })
      queryClient.setQueryData(['settings'], settings)
      // A hardware setting changes which encoder new streams get, and a new device is probed again.
      if (Object.keys(patch).some((k) => /^(KOWNIP_TRANSCODE_|MOSS_)HWACCEL/.test(k))) void queryClient.invalidateQueries({ queryKey: ['transcode-hardware'] })
      // The public URL and the sign-in settings change what moss offers on the sign-in page.
      if (['KOWNIP_SERVER_PUBLIC_URL', 'KOWNIP_ACCOUNTS_SIGNIN_METHODS', 'KOWNIP_SIGNIN_ARTWORK'].some((k) => k in patch)) void queryClient.invalidateQueries({ queryKey: serverInfoKeys.all })
    },
  })
}

/** A job's failed tasks (the only ones moss keeps), refetched while the job is active. */
export function useJobTasks(jobId: string | undefined, active: boolean, state: TaskState = 'failed') {
  const refresh = useRefreshInterval()
  return useQuery({
    ...jobTasksQuery(jobId, state),
    refetchInterval: active ? refresh : false,
  })
}

/** One task. moss deletes a task once it succeeds, so a 404 means it finished or never existed. */
export function useTask(taskId: string | undefined) {
  const refresh = useRefreshInterval()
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

