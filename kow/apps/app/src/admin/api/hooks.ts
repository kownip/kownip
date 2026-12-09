import { useMutation, useQueries, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { useEffect, useRef } from 'react'
import { useToast, ApiError, describeError, POLL, pollWhile, dashboardKeys, jobKeys, jobTaskKeys, jobsKeys, librariesQuery, libraryKeys, useJob as useSharedJob, queueKeys, scanKeys, serverInfoKeys } from '@kow/shared'
import { type Job, type JobStarted, type TaskState, cancelJob, promoteJob, reindexSearch, retryTask, createLibrary, deleteLibrary, getJobLogs, getSettings, getTranscodeHardware, type TranscodeHardware, importLibraries, listDirectories, previewLibraryImport, patchSettings, refreshLibraryMetadata, scanLibrary, updateLibrary } from './client'
import { dashboardQuery, jobTasksQuery, jobsQuery, latestScanQuery, schedulerQueueQuery, taskKeys, taskQuery } from './queries/jobs'
import { useRefreshInterval } from '../prefs'
import { jobsChanged, librariesChanged } from '../../changed'

/** The libraries. No timer: they change when an admin edits them, and when a scan ends (see `useLatestScans`). */
export function useLibraries() {
  return useQuery(librariesQuery())
}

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

/** The latest scan job of each library, in library order. Holds the failed-file lists.
 *  When a scan starts or ends, the libraries refetch too, so `last_scan_at` stays current. */
export function useLatestScans(libraryIds: string[]) {
  const refresh = useRefreshInterval()
  const queryClient = useQueryClient()
  const scans = useQueries({
    queries: libraryIds.map((id) => ({
      ...latestScanQuery(id),
      refetchInterval: refresh,
    })),
  })
  const signature = scans.map((scan) => (scan.data ? `${scan.data.id}:${scan.data.state}` : '')).join(',')
  const loaded = scans.every((scan) => scan.data !== undefined)
  const seen = useRef<string | undefined>(undefined)
  useEffect(() => {
    if (!loaded) return
    if (seen.current !== undefined && seen.current !== signature) void queryClient.invalidateQueries({ queryKey: libraryKeys.all })
    seen.current = signature
  }, [loaded, signature, queryClient])
  return scans
}

/** Add a library. On success the libraries list and the dashboard refetch. */
export function useCreateLibrary() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: createLibrary,
    onSuccess: () => {
      librariesChanged(queryClient)
      void queryClient.invalidateQueries({ queryKey: libraryKeys.all })
      void queryClient.invalidateQueries({ queryKey: dashboardKeys.all })
    },
  })
}

/** Add many libraries at once. On success the libraries list and the dashboard refetch. */
export function useImportLibraries() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: importLibraries,
    onSuccess: () => {
      librariesChanged(queryClient)
      void queryClient.invalidateQueries({ queryKey: libraryKeys.all })
      void queryClient.invalidateQueries({ queryKey: dashboardKeys.all })
    },
  })
}

/** One host folder's subdirectories, for the folder picker. Always read again: the person makes a missing folder outside
    kow, then opens the picker to find it. */
export function useDirectories(path: string | undefined) {
  return useQuery({ queryKey: ['directories', path ?? '/'], queryFn: () => listDirectories(path), staleTime: 0 })
}

/** Looks inside a folder and says what it is: one library, or a media root of libraries. Cached per folder. */
export function useDetectFolder() {
  const queryClient = useQueryClient()
  return (path: string) =>
    queryClient.fetchQuery({ queryKey: ['library-import-preview', path], queryFn: () => previewLibraryImport(path), staleTime: 0 })
}

export function useDashboard() {
  const refresh = useRefreshInterval()
  return useQuery({ ...dashboardQuery(), refetchInterval: refresh })
}

type MutationOp = 'scan' | 'metadata' | 'cancel' | 'update' | 'delete' | 'promote' | 'retry' | 'title'

/** What a failed library or job call means, chosen by `code` and never by the message (API.md). */
export function mutationMessage(error: unknown, op: MutationOp): string {
  if (error instanceof ApiError) {
    switch (error.code) {
      case 'not_running':
        return op === 'promote' ? 'That job has already finished.' : 'That job has already stopped.'
      case 'not_failed':
        return 'That task is not failed any more.'
      case 'job_inactive':
        return 'Its job was canceled or failed, so the task cannot run again.'
      case 'not_in_library':
        return 'No library holds this title, so there is nothing to refresh.'
      case 'library_busy':
        return 'A job is running for this library. Cancel it before removing the library.'
      case 'invalid_name':
        return 'kownip refused that name. Keep it under 200 characters.'
      case 'invalid_scan_interval':
        return 'That scan interval is not valid.'
      case 'not_found':
        return op === 'delete'
          ? 'That library no longer exists.'
          : op === 'title'
            ? 'kownip has no stored record for that title.'
            : op === 'retry'
              ? 'That task is gone. kownip deletes a task once it succeeds.'
              : 'kownip could not find that library or job.'
      case 'files_not_writable':
        return "Kownip can't delete files in that folder. Remove the library without deleting its files."
      case 'unsafe_root':
        return 'That folder is too broad to delete files from. Remove the library without deleting its files.'
      case 'shutting_down':
        return 'kownip is shutting down. Try again once it is back.'
      default:
        return describeError(error, '').message
    }
  }
  return describeError(error, '').message
}

/** Libraries and jobs change with every mutation; the per-library latest scan changes with most. */
function invalidateLibraryData(queryClient: QueryClient, libraryId: string) {
  jobsChanged(queryClient)
  void queryClient.invalidateQueries({ queryKey: jobsKeys.all })
  void queryClient.invalidateQueries({ queryKey: scanKeys.library(libraryId) })
  return queryClient.invalidateQueries({ queryKey: libraryKeys.all })
}

/** What a start route's 202 says. `promoted` means a job of that kind was already active and was raised, not
    duplicated. */
export const ALREADY_RUNNING = 'Already running, moved to the front.'
export const startedToast = (started: string, job: Pick<JobStarted, 'promoted'> | undefined) =>
  job?.promoted ? ALREADY_RUNNING : started

export function useScanLibrary() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: scanLibrary,
    onSuccess: (started, libraryId) => {
      toast(startedToast('Scan started.', started))
      invalidateLibraryData(queryClient, libraryId)
    },
    onError: (error) => toast(mutationMessage(error, 'scan')),
  })
}

/** Scan every library. One toast for the batch, not one per library. */
export function useScanAllLibraries() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: (libraryIds: string[]) => Promise.all(libraryIds.map(scanLibrary)),
    onSuccess: (jobs, libraryIds) => {
      const moved = jobs.filter((j) => j.promoted).length
      toast(moved > 0 ? `Scanning all libraries. ${moved} already running, moved to the front.` : 'Scanning all libraries.')
      jobsChanged(queryClient)
      void queryClient.invalidateQueries({ queryKey: libraryKeys.all })
      void queryClient.invalidateQueries({ queryKey: jobsKeys.all })
      for (const id of libraryIds) void queryClient.invalidateQueries({ queryKey: scanKeys.library(id) })
    },
    onError: (error) => toast(mutationMessage(error, 'scan')),
  })
}

export function useRefreshLibraryMetadata() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: refreshLibraryMetadata,
    onSuccess: (started, libraryId) => {
      toast(startedToast('Metadata refresh started.', started))
      invalidateLibraryData(queryClient, libraryId)
    },
    onError: (error) => toast(mutationMessage(error, 'metadata')),
  })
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

export function useUpdateLibrary() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: ({ id, patch }: { id: string; patch: Parameters<typeof updateLibrary>[1] }) =>
      updateLibrary(id, patch),
    onSuccess: (library) => {
      toast('Library saved.')
      librariesChanged(queryClient)
      return invalidateLibraryData(queryClient, library.id)
    },
    onError: (error) => toast(mutationMessage(error, 'update')),
  })
}

/** One library that a batch call could not apply to, with the reason moss gave. */
export interface BulkFailure {
  id: string
  error: unknown
}

export interface BulkOutcome {
  ok: string[]
  failed: BulkFailure[]
  /** How many of the `ok` starts joined a job that was already active, and raised it. */
  promoted: number
}

/** Wait for every call, then split the settled results. One failure never stops the others. */
async function bulkAll(ids: string[], call: (id: string) => Promise<unknown>): Promise<BulkOutcome> {
  const results = await Promise.allSettled(ids.map((id) => call(id)))
  const outcome: BulkOutcome = { ok: [], failed: [], promoted: 0 }
  results.forEach((result, index) => {
    const id = ids[index]
    if (id === undefined) return
    if (result.status === 'fulfilled') {
      outcome.ok.push(id)
      if ((result.value as { promoted?: boolean } | undefined)?.promoted) outcome.promoted += 1
    }
    else outcome.failed.push({ id, error: result.reason })
  })
  return outcome
}

/** One invalidation per batch, not one per library: libraries, jobs and the dashboard once, scans per id. */
function invalidateBatch(queryClient: QueryClient, ids: string[]) {
  jobsChanged(queryClient)
  void queryClient.invalidateQueries({ queryKey: libraryKeys.all })
  void queryClient.invalidateQueries({ queryKey: jobsKeys.all })
  void queryClient.invalidateQueries({ queryKey: dashboardKeys.all })
  for (const id of ids) void queryClient.invalidateQueries({ queryKey: scanKeys.library(id) })
}

/** A batch summary: what happened, then the count and reason of anything that did not. */
function batchToast(outcome: BulkOutcome, op: 'scan' | 'metadata' | 'delete'): string {
  const libraries = (n: number) => `${n} ${n === 1 ? 'library' : 'libraries'}`
  const done = outcome.ok.length
  const head =
    op === 'scan'
      ? `Scanning ${libraries(done)}.`
      : op === 'metadata'
        ? `Metadata refresh started for ${libraries(done)}.`
        : `Removed ${libraries(done)}.`
  const moved = outcome.promoted > 0 ? ` ${outcome.promoted} already running, moved to the front.` : ''
  if (outcome.failed.length === 0) return head + moved
  const reasons = new Map<string, number>()
  for (const failure of outcome.failed) {
    const message = mutationMessage(failure.error, op)
    reasons.set(message, (reasons.get(message) ?? 0) + 1)
  }
  const tail = [...reasons]
    .map(([message, count]) => `${libraries(count)} failed: ${message}`)
    .join(' ')
  return done === 0 ? tail : `${head}${moved} ${tail}`
}

/** Scan a selection. One toast for the batch, never one per library. */
export function useScanLibraries() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: (ids: string[]) => bulkAll(ids, scanLibrary),
    onSuccess: (outcome, ids) => {
      toast(batchToast(outcome, 'scan'))
      invalidateBatch(queryClient, ids)
    },
  })
}

/** Refresh metadata for a selection. One toast for the batch. */
export function useRefreshLibrariesMetadata() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: (ids: string[]) => bulkAll(ids, refreshLibraryMetadata),
    onSuccess: (outcome, ids) => {
      toast(batchToast(outcome, 'metadata'))
      invalidateBatch(queryClient, ids)
    },
  })
}

/** Remove a selection. Callers read the outcome to keep the failed libraries selected. */
export function useDeleteLibraries() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: ({ ids, deleteFiles }: { ids: string[]; deleteFiles?: boolean }) =>
      bulkAll(ids, (id) => deleteLibrary(id, deleteFiles)),
    onSuccess: (outcome, { ids }) => {
      toast(batchToast(outcome, 'delete'))
      librariesChanged(queryClient)
      invalidateBatch(queryClient, ids)
    },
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

