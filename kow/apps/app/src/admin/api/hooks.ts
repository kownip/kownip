import { keepPreviousData, useMutation, useQueries, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import { useToast, ApiError, describeError } from '@kow/shared'
import { type Job, type Library, type LibraryFileState, type LibraryFiles, type JobStarted, type TaskState, type Title, type TitlesPage, cancelJob, getQueue, getTask, getTitleMetadata, listJobTasks, listLibraryFiles, promoteJob, refreshTitleMetadata, reindexSearch, retryTask, createLibrary, deleteLibrary, getJob, getJobLogs, getLatestScan, getSettings, getTranscodeHardware, importLibraries, listDirectories, listJobs, previewLibraryImport, listTitles, listLibraries, patchSettings, refreshLibraryMetadata, scanLibrary, updateLibrary } from './client'
import { getDashboard } from './dashboard'
import { useRefreshInterval } from '../prefs'
import { jobsChanged, librariesChanged } from '../../changed'

/** The libraries. No timer: they change when an admin edits them, and when a scan ends (see `useLatestScans`). */
export function useLibraries() {
  return useQuery({ queryKey: ['libraries'], queryFn: listLibraries })
}

export const TITLES_PAGE_SIZE = 25

/** Page sizes the items page offers, in order; `all` is unlimited. */
export const TITLE_PAGE_SIZES = [25, 50, 100, 200, 'all'] as const
export type TitlePageSize = (typeof TITLE_PAGE_SIZES)[number]

/** moss's per-request ceiling used while walking every cursor page for "Unlimited". */
const UNLIMITED_FETCH_SIZE = 200
/** A defensive stop for "Unlimited": never fetch more pages than this, even if moss keeps a cursor. */
const UNLIMITED_MAX_PAGES = 200
/** A defensive stop for "Unlimited": never accumulate more items than this. */
export const UNLIMITED_MAX_ITEMS = 40000

/** The accumulated result of walking every cursor page for "Unlimited"; `capped` marks a defensive stop. */
interface UnlimitedTitles extends TitlesPage {
  capped: boolean
}

async function listAllTitles(library: Library, q: string): Promise<UnlimitedTitles> {
  const items: Title[] = []
  let cursor: string | undefined
  let pages = 0
  while (true) {
    const page = await listTitles(library, { q, cursor, limit: UNLIMITED_FETCH_SIZE })
    items.push(...page.items)
    pages += 1
    cursor = page.next_cursor ?? undefined
    if (cursor === undefined) return { items, next_cursor: null, capped: false }
    if (pages >= UNLIMITED_MAX_PAGES || items.length >= UNLIMITED_MAX_ITEMS) {
      return { items, next_cursor: null, capped: true }
    }
  }
}

/** A library's titles. A page at a time by default: moss's cursors are opaque, so the pager keeps the cursor
    of every page it has been to — `next` follows the page's `next_cursor`, `prev` goes back down the stack.
    A new library, search or page size starts again at the first page. With `pageSize === 'all'` it walks every
    cursor page once and returns the whole list (with a defensive cap). */
export function useLibraryTitles(library: Library | undefined, q: string, pageSize: TitlePageSize = TITLES_PAGE_SIZE) {
  const unlimited = pageSize === 'all'
  const scope = `${library?.id ?? ''}|${q}|${pageSize}`
  const [state, setState] = useState<{ scope: string; cursors: (string | undefined)[] }>({ scope, cursors: [undefined] })
  if (state.scope !== scope) setState({ scope, cursors: [undefined] })
  const cursors = state.scope === scope ? state.cursors : [undefined]
  const cursor = cursors[cursors.length - 1]
  const query = useQuery({
    queryKey: ['library-titles', library?.id, q, pageSize, cursor],
    enabled: library !== undefined,
    queryFn: unlimited
      ? () => listAllTitles(library as Library, q)
      : () => listTitles(library as Library, { q, cursor, limit: pageSize as number }),
    placeholderData: keepPreviousData,
  })
  const nextCursor = query.data?.next_cursor ?? undefined
  return {
    query,
    pageSize,
    unlimited,
    /** True when "Unlimited" stopped at the defensive cap before moss's last page. */
    capped: unlimited && (query.data as UnlimitedTitles | undefined)?.capped === true,
    /** 1-based. */
    pageNumber: cursors.length,
    hasPrev: !unlimited && cursors.length > 1,
    hasNext: !unlimited && nextCursor !== undefined,
    next: () => { if (!unlimited && nextCursor !== undefined) setState({ scope, cursors: [...cursors, nextCursor] }) },
    prev: () => setState({ scope, cursors: cursors.slice(0, -1) }),
  }
}

export function useJobs() {
  const refresh = useRefreshInterval()
  return useQuery({ queryKey: ['jobs'], queryFn: listJobs, refetchInterval: refresh })
}

/** One job by id, polled while it is queued, running or paused and left alone once it ends. */
export function useJob(jobId: string | undefined) {
  const refresh = useRefreshInterval()
  return useQuery({
    queryKey: ['job', jobId],
    queryFn: () => getJob(jobId ?? ''),
    enabled: jobId !== undefined,
    refetchInterval: (query) => (isActiveState(query.state.data?.state) ? refresh : false),
  })
}

/** A job that is still going to change: queued, running or paused. */
export const isActiveState = (state: string | undefined) => state === 'queued' || state === 'running' || state === 'paused'

/** One job's log. It refetches while the job runs, and once more when it stops, so the last lines land. */
export function useJobLogs(jobId: string | undefined, running: boolean) {
  return useQuery({
    queryKey: ['job-logs', jobId, running],
    // A job that runs again can stop within the fresh time of the log it left: always read the log when the key changes.
    staleTime: 0,
    queryFn: () => getJobLogs(jobId ?? ''),
    enabled: jobId !== undefined,
    refetchInterval: running ? 2000 : false,
  })
}

/** The latest scan job of each library, in library order. Holds the failed-file lists.
 *  When a scan starts or ends, the libraries refetch too, so `last_scan_at` stays current. */
export function useLatestScans(libraryIds: string[]) {
  const refresh = useRefreshInterval()
  const queryClient = useQueryClient()
  const scans = useQueries({
    queries: libraryIds.map((id) => ({
      queryKey: ['scan', id],
      queryFn: () => getLatestScan(id),
      refetchInterval: refresh,
    })),
  })
  const signature = scans.map((scan) => (scan.data ? `${scan.data.id}:${scan.data.state}` : '')).join(',')
  const loaded = scans.every((scan) => scan.data !== undefined)
  const seen = useRef<string | undefined>(undefined)
  useEffect(() => {
    if (!loaded) return
    if (seen.current !== undefined && seen.current !== signature) void queryClient.invalidateQueries({ queryKey: ['libraries'] })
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
      void queryClient.invalidateQueries({ queryKey: ['libraries'] })
      void queryClient.invalidateQueries({ queryKey: ['dashboard'] })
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
      void queryClient.invalidateQueries({ queryKey: ['libraries'] })
      void queryClient.invalidateQueries({ queryKey: ['dashboard'] })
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
  return useQuery({ queryKey: ['dashboard'], queryFn: getDashboard, refetchInterval: refresh })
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
  void queryClient.invalidateQueries({ queryKey: ['jobs'] })
  void queryClient.invalidateQueries({ queryKey: ['scan', libraryId] })
  return queryClient.invalidateQueries({ queryKey: ['libraries'] })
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
      void queryClient.invalidateQueries({ queryKey: ['libraries'] })
      void queryClient.invalidateQueries({ queryKey: ['jobs'] })
      for (const id of libraryIds) void queryClient.invalidateQueries({ queryKey: ['scan', id] })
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
      if (job.kind === 'reindex') void queryClient.invalidateQueries({ queryKey: ['jobs'] })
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

export function useDeleteLibrary() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: ({ id, deleteFiles }: { id: string; deleteFiles?: boolean }) => deleteLibrary(id, deleteFiles),
    onSuccess: (_result, { id: libraryId }) => {
      toast('Library removed.')
      librariesChanged(queryClient)
      invalidateLibraryData(queryClient, libraryId)
    },
    onError: (error) => toast(mutationMessage(error, 'delete')),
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
  void queryClient.invalidateQueries({ queryKey: ['libraries'] })
  void queryClient.invalidateQueries({ queryKey: ['jobs'] })
  void queryClient.invalidateQueries({ queryKey: ['dashboard'] })
  for (const id of ids) void queryClient.invalidateQueries({ queryKey: ['scan', id] })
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
    refetchInterval: (q) => (watching || (q.state.data?.enabled && q.state.data.backends.length === 0) ? 3000 : false),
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
      if (['KOWNIP_SERVER_PUBLIC_URL', 'KOWNIP_ACCOUNTS_SIGNIN_METHODS', 'KOWNIP_SIGNIN_ARTWORK'].some((k) => k in patch)) void queryClient.invalidateQueries({ queryKey: ['server-info'] })
    },
  })
}

/** A job's failed tasks (the only ones moss keeps), refetched while the job is active. */
export function useJobTasks(jobId: string | undefined, active: boolean, state: TaskState = 'failed') {
  const refresh = useRefreshInterval()
  return useQuery({
    queryKey: ['job-tasks', jobId, state],
    queryFn: () => listJobTasks(jobId ?? '', state),
    enabled: jobId !== undefined,
    refetchInterval: active ? refresh : false,
  })
}

/** One task. moss deletes a task once it succeeds, so a 404 means it finished or never existed. */
export function useTask(taskId: string | undefined) {
  const refresh = useRefreshInterval()
  return useQuery({
    queryKey: ['task', taskId],
    queryFn: () => getTask(taskId ?? ''),
    enabled: taskId !== undefined,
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
      void queryClient.setQueryData(['job', job.id], job)
      void queryClient.invalidateQueries({ queryKey: ['jobs'] })
      void queryClient.invalidateQueries({ queryKey: ['queue'] })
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
      void queryClient.invalidateQueries({ queryKey: ['job-tasks'] })
      void queryClient.invalidateQueries({ queryKey: ['task', task.id] })
      void queryClient.invalidateQueries({ queryKey: ['library-files'] })
      void queryClient.invalidateQueries({ queryKey: ['job'] })
      void queryClient.invalidateQueries({ queryKey: ['queue'] })
    },
    onError: (error) => toast(mutationMessage(error, 'retry')),
  })
}

/** The scheduler's lanes and queue depth, polled. */
export function useSchedulerQueue(enabled = true) {
  const refresh = useRefreshInterval()
  return useQuery({ queryKey: ['queue'], queryFn: getQueue, refetchInterval: refresh, enabled })
}

/** A library's files with no probe result, one page at a time; `more` appends the next page. */
export function useLibraryFiles(libraryId: string | undefined, state: LibraryFileState) {
  const queryClient = useQueryClient()
  const key = ['library-files', libraryId, state]
  const first = useQuery({
    queryKey: key,
    queryFn: () => listLibraryFiles(libraryId ?? '', { state }),
    enabled: libraryId !== undefined,
  })
  const [extra, setExtra] = useState<{ scope: string; pages: LibraryFiles[]; busy: boolean; error: boolean }>({ scope: '', pages: [], busy: false, error: false })
  const scope = `${libraryId}|${state}|${first.dataUpdatedAt}`
  const pages = extra.scope === scope ? extra.pages : []
  const last = pages.length ? pages[pages.length - 1] : first.data
  const items = [...(first.data?.items ?? []), ...pages.flatMap((p) => p.items)]
  return {
    query: first,
    items,
    total: first.data?.total,
    hasMore: !!last?.next_after,
    loadingMore: extra.scope === scope && extra.busy,
    moreError: extra.scope === scope && extra.error,
    more: async () => {
      if (!libraryId || !last?.next_after) return
      setExtra({ scope, pages, busy: true, error: false })
      try {
        const next = await queryClient.fetchQuery({
          queryKey: [...key, last.next_after],
          queryFn: () => listLibraryFiles(libraryId, { state, after: last.next_after }),
          staleTime: 0,
        })
        setExtra({ scope, pages: [...pages, next], busy: false, error: false })
      } catch {
        setExtra({ scope, pages, busy: false, error: true })
      }
    },
  }
}

/** One title's stored provider record. */
export function useTitleMetadata(id: string | undefined) {
  return useQuery({ queryKey: ['title-metadata', id], queryFn: () => getTitleMetadata(id ?? ''), enabled: id !== undefined })
}

/** Refresh one title now: moss queues a task per movie or series that uses the record. */
export function useRefreshTitle() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: refreshTitleMetadata,
    onSuccess: ({ queued }, id) => {
      toast(queued === 1 ? 'Refresh queued.' : `Refresh queued for ${queued} titles.`)
      void queryClient.invalidateQueries({ queryKey: ['queue'] })
      void queryClient.invalidateQueries({ queryKey: ['title-metadata', id] })
    },
    onError: (error) => toast(mutationMessage(error, 'title')),
  })
}
