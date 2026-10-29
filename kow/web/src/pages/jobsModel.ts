import type { Job, Library } from '../api/client'
import { isMetadataResult, isScanResult } from './librariesModel'

/** One row of the jobs table: the job and the library it runs on, if that library still exists. */
export interface JobRow {
  job: Job
  library: Library | undefined
}

export const KIND_WORD: Record<Job['kind'], string> = { scan: 'Scan', metadata: 'Metadata' }

/** Every state a job presents as, including the ones moss 0.16 sends beyond the pinned spec. */
export type JobStateKey = 'running' | 'queued' | 'paused' | 'succeeded' | 'failed' | 'canceled'
export type JobFilter = 'all' | Job['kind'] | JobStateKey

/**
 * The state a job presents as. The pinned spec lags moss 0.16: moss sends `completed` where the
 * spec says `succeeded`, and can queue or pause a job. The raw job keeps its own word.
 * Remove with the pin move.
 */
export function jobStateKey(state: string): string {
  return state === 'completed' ? 'succeeded' : state
}

const STATE_LABEL: Record<JobStateKey, string> = {
  running: 'Running',
  queued: 'Queued',
  paused: 'Paused',
  succeeded: 'Succeeded',
  failed: 'Failed',
  canceled: 'Canceled',
}

const titleCase = (state: string) =>
  state.replace(/[_-]+/g, ' ').replace(/\b[a-z]/g, (letter) => letter.toUpperCase())

/** A state's readable label; an unknown one is title-cased, so a state is never blank. */
export function jobStateLabel(state: string): string {
  const key = jobStateKey(state)
  return STATE_LABEL[key as JobStateKey] ?? (titleCase(key) || 'Unknown')
}

/** Issues first when sorting, then the finished states; anything unknown goes last. */
const STATE_RANK: Record<JobStateKey, number> = {
  running: 0,
  queued: 1,
  paused: 2,
  failed: 3,
  canceled: 4,
  succeeded: 5,
}

export const jobStateRank = (state: string): number =>
  STATE_RANK[jobStateKey(state) as JobStateKey] ?? 6

export const FILTER_LABEL: Record<JobFilter, string> = {
  all: 'All jobs',
  scan: 'Scans',
  metadata: 'Metadata',
  running: 'Running',
  queued: 'Queued',
  paused: 'Paused',
  failed: 'Failed',
  succeeded: 'Succeeded',
  canceled: 'Canceled',
}
export const FILTER_GROUPS: JobFilter[][] = [
  ['all'],
  ['scan', 'metadata'],
  ['running', 'queued', 'paused', 'failed', 'succeeded', 'canceled'],
]

export const matchesFilter = (job: Job, filter: JobFilter) =>
  filter === 'all' || job.kind === filter || jobStateKey(job.state) === filter

export const jobTitle = (row: JobRow) =>
  `${KIND_WORD[row.job.kind]} · ${row.library?.name ?? 'Removed library'}`

/** Elapsed seconds; a running job counts up to `now`. */
export function elapsedSeconds(job: Job, now: Date): number {
  const end = job.finished_at ? new Date(job.finished_at).getTime() : now.getTime()
  return Math.max(0, Math.round((end - new Date(job.started_at).getTime()) / 1000))
}

export function formatElapsed(seconds: number): string {
  const m = Math.floor(seconds / 60)
  return m ? `${m} m ${String(seconds % 60).padStart(2, '0')} s` : `${seconds} s`
}

const num = (n: number) => n.toLocaleString('en-GB')

/** The result in the words of the trade, or undefined while the job has reported nothing. */
export function resultSummary(job: Job): string | undefined {
  const r = job.result
  if (!r) return undefined
  if (isScanResult(r)) {
    const parts = [`${num(r.found)} found`, `${num(r.added)} added`, `${num(r.updated)} updated`]
    if (r.removed) parts.push(`${num(r.removed)} removed`)
    if (r.failed.length) parts.push(`${num(r.failed.length)} failed`)
    return parts.join(' · ')
  }
  if (isMetadataResult(r)) {
    const parts = [`${num(r.matched)} matched`, `${num(r.unmatched)} unmatched`]
    if (r.skipped) parts.push(`${num(r.skipped)} skipped`)
    if (r.failed) parts.push(`${num(r.failed)} failed`)
    return parts.join(' · ')
  }
  return undefined
}

export type JobSortKey = 'job' | 'kind' | 'started' | 'elapsed' | 'state'
