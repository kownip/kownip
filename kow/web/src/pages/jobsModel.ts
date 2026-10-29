import type { Job, Library } from '../api/client'
import { isMetadataResult, isScanResult } from './librariesModel'

/** One row of the jobs table: the job and the library it runs on, if that library still exists. */
export interface JobRow {
  job: Job
  library: Library | undefined
}

export type JobFilter = 'all' | Job['kind'] | Job['state']

export const KIND_WORD: Record<Job['kind'], string> = { scan: 'Scan', metadata: 'Metadata' }
export const STATE_WORD: Record<Job['state'], string> = {
  running: 'Running',
  succeeded: 'Succeeded',
  failed: 'Failed',
  canceled: 'Canceled',
}

export const FILTER_LABEL: Record<JobFilter, string> = {
  all: 'All jobs',
  scan: 'Scans',
  metadata: 'Metadata',
  running: 'Running',
  failed: 'Failed',
  succeeded: 'Succeeded',
  canceled: 'Canceled',
}
export const FILTER_GROUPS: JobFilter[][] = [
  ['all'],
  ['scan', 'metadata'],
  ['running', 'failed', 'succeeded', 'canceled'],
]

export const matchesFilter = (job: Job, filter: JobFilter) =>
  filter === 'all' || job.kind === filter || job.state === filter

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
