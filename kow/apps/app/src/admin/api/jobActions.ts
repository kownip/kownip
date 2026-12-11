/* What the library and job mutations share: their messages, their batches and what they refresh. */
import type { QueryClient } from '@tanstack/react-query'
import { ApiError, dashboardKeys, describeError, jobsKeys, libraryKeys, scanKeys, type JobStarted } from '@kow/shared'
import { jobsChanged } from '../../changed'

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
export function invalidateLibraryData(queryClient: QueryClient, libraryId: string) {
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
export async function bulkAll(ids: string[], call: (id: string) => Promise<unknown>): Promise<BulkOutcome> {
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
export function invalidateBatch(queryClient: QueryClient, ids: string[]) {
  jobsChanged(queryClient)
  void queryClient.invalidateQueries({ queryKey: libraryKeys.all })
  void queryClient.invalidateQueries({ queryKey: jobsKeys.all })
  void queryClient.invalidateQueries({ queryKey: dashboardKeys.all })
  for (const id of ids) void queryClient.invalidateQueries({ queryKey: scanKeys.library(id) })
}

/** A batch summary: what happened, then the count and reason of anything that did not. */
export function batchToast(outcome: BulkOutcome, op: 'scan' | 'metadata' | 'delete'): string {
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
