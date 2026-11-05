import { keepPreviousData, useMutation, useQueries, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { useToast, ApiError } from '@kow/shared'
import { type Library, type Title, type TitlesPage, cancelJob, createLibrary, deleteLibrary, getJob, getJobLogs, getLatestScan, getSettings, importLibraries, listDirectories, listJobs, previewLibraryImport, listTitles, listLibraries, patchSettings, refreshLibraryMetadata, scanLibrary, updateLibrary } from './client'
import { getDashboard } from './dashboard'
import { useRefreshInterval } from '../prefs'

export function useLibraries() {
  const refresh = useRefreshInterval()
  return useQuery({ queryKey: ['libraries'], queryFn: listLibraries, refetchInterval: refresh })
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

/** One job by id, polled while it runs and left alone once it ends. */
export function useJob(jobId: string | undefined) {
  const refresh = useRefreshInterval()
  return useQuery({
    queryKey: ['job', jobId],
    queryFn: () => getJob(jobId ?? ''),
    enabled: jobId !== undefined,
    refetchInterval: (query) => (query.state.data?.state === 'running' ? refresh : false),
  })
}

/** One job's log. It refetches while the job runs, and once more when it stops, so the last lines land. */
export function useJobLogs(jobId: string | undefined, running: boolean) {
  return useQuery({
    queryKey: ['job-logs', jobId, running],
    queryFn: () => getJobLogs(jobId ?? ''),
    enabled: jobId !== undefined,
    refetchInterval: running ? 2000 : false,
  })
}

/** The latest scan job of each library, in library order. Holds the failed-file lists. */
export function useLatestScans(libraryIds: string[]) {
  const refresh = useRefreshInterval()
  return useQueries({
    queries: libraryIds.map((id) => ({
      queryKey: ['scan', id],
      queryFn: () => getLatestScan(id),
      refetchInterval: refresh,
    })),
  })
}

/** Add a library. On success the libraries list and the dashboard refetch. */
export function useCreateLibrary() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: createLibrary,
    onSuccess: () => {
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
      void queryClient.invalidateQueries({ queryKey: ['libraries'] })
      void queryClient.invalidateQueries({ queryKey: ['dashboard'] })
    },
  })
}

/** One host folder's subdirectories, for the folder picker. */
export function useDirectories(path: string | undefined) {
  return useQuery({ queryKey: ['directories', path ?? '/'], queryFn: () => listDirectories(path) })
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

type MutationOp = 'scan' | 'metadata' | 'cancel' | 'update' | 'delete'

/** What a failed library or job call means, chosen by `code` and never by the message (API.md). */
export function mutationMessage(error: unknown, op: MutationOp): string {
  if (error instanceof ApiError) {
    switch (error.code) {
      case 'already_running':
        return op === 'metadata'
          ? 'A metadata refresh is already running for this library.'
          : 'A scan is already running for this library.'
      case 'not_running':
        return 'That job has already stopped.'
      case 'library_busy':
        return 'A job is running for this library. Cancel it before removing the library.'
      case 'invalid_name':
        return 'moss refused that name. Keep it under 200 characters.'
      case 'invalid_scan_interval':
        return 'That scan interval is not valid.'
      case 'not_found':
        return op === 'delete'
          ? 'That library no longer exists.'
          : 'moss could not find that library or job.'
      case 'files_not_writable':
        return "Kownip can't delete files in that folder. Remove the library without deleting its files."
      case 'unsafe_root':
        return 'That folder is too broad to delete files from. Remove the library without deleting its files.'
      case 'shutting_down':
        return 'moss is shutting down. Try again once it is back.'
      default:
        return `moss refused the request (${error.code}).`
    }
  }
  return "Couldn't reach moss. Is it running?"
}

/** Libraries and jobs change with every mutation; the per-library latest scan changes with most. */
function invalidateLibraryData(queryClient: QueryClient, libraryId: string) {
  void queryClient.invalidateQueries({ queryKey: ['libraries'] })
  void queryClient.invalidateQueries({ queryKey: ['jobs'] })
  void queryClient.invalidateQueries({ queryKey: ['scan', libraryId] })
}

export function useScanLibrary() {
  const queryClient = useQueryClient()
  const toast = useToast()
  return useMutation({
    mutationFn: scanLibrary,
    onSuccess: (_job, libraryId) => {
      toast('Scan started.')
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
    onSuccess: (_jobs, libraryIds) => {
      toast('Scanning all libraries.')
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
    onSuccess: (_job, libraryId) => {
      toast('Metadata refresh started.')
      invalidateLibraryData(queryClient, libraryId)
    },
    onError: (error) => toast(mutationMessage(error, 'metadata')),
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
      invalidateLibraryData(queryClient, library.id)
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
}

/** Wait for every call, then split the settled results. One failure never stops the others. */
async function bulkAll(ids: string[], call: (id: string) => Promise<unknown>): Promise<BulkOutcome> {
  const results = await Promise.allSettled(ids.map((id) => call(id)))
  const outcome: BulkOutcome = { ok: [], failed: [] }
  results.forEach((result, index) => {
    const id = ids[index]
    if (id === undefined) return
    if (result.status === 'fulfilled') outcome.ok.push(id)
    else outcome.failed.push({ id, error: result.reason })
  })
  return outcome
}

/** One invalidation per batch, not one per library: libraries, jobs and the dashboard once, scans per id. */
function invalidateBatch(queryClient: QueryClient, ids: string[]) {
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
  if (outcome.failed.length === 0) return head
  const reasons = new Map<string, number>()
  for (const failure of outcome.failed) {
    const message = mutationMessage(failure.error, op)
    reasons.set(message, (reasons.get(message) ?? 0) + 1)
  }
  const tail = [...reasons]
    .map(([message, count]) => `${libraries(count)} failed: ${message}`)
    .join(' ')
  return done === 0 ? tail : `${head} ${tail}`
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
      invalidateBatch(queryClient, ids)
    },
  })
}

export function useSettings() {
  return useQuery({ queryKey: ['settings'], queryFn: getSettings, refetchInterval: 15000 })
}

/** Change settings. moss answers with the whole list, which replaces the cache so every row is current. */
export function usePatchSettings() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: patchSettings,
    onSuccess: (settings) => queryClient.setQueryData(['settings'], settings),
  })
}
