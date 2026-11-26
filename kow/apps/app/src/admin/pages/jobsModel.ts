import type { Job, Library } from '../api/client'
import { isMetadataResult, isScanResult } from './librariesModel'

/** One row of the jobs table: the job and the library it runs on, if that library still exists. */
export interface JobRow {
  job: Job
  library: Library | undefined
}

/** A finished job can run again; a scan or metadata job needs its library to still exist. */
export const canRerun = (row: JobRow): boolean =>
  !['queued', 'running', 'paused'].includes(row.job.state) && (row.job.kind === 'reindex' || row.library !== undefined)

export const KIND_WORD: Record<Job['kind'], string> = {
  scan: 'Scan', metadata: 'Metadata', reindex: 'Search reindex', 'title-search': 'Title search', 'title-move': 'Title move',
  'wanted-missing': 'Missing search', 'wanted-cutoff': 'Cutoff search', 'rss-sync': 'RSS sync',
}

/** Every state a job presents as. */
export type JobStateKey = 'running' | 'queued' | 'paused' | 'succeeded' | 'failed' | 'canceled'
export type JobFilter = 'all' | Job['kind'] | JobStateKey

/** The state a job presents as: moss's `completed` shows as "Succeeded". The raw job keeps its own word. */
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
  reindex: 'Search reindexes',
  'title-search': 'Title searches',
  'title-move': 'Title moves',
  'wanted-missing': 'Missing searches',
  'wanted-cutoff': 'Cutoff searches',
  'rss-sync': 'RSS syncs',
  running: 'Running',
  queued: 'Queued',
  paused: 'Paused',
  failed: 'Failed',
  succeeded: 'Succeeded',
  canceled: 'Canceled',
}
export const FILTER_GROUPS: JobFilter[][] = [
  ['all'],
  ['scan', 'metadata', 'reindex'],
  ['running', 'queued', 'paused', 'failed', 'succeeded', 'canceled'],
]

export const matchesFilter = (job: Job, filter: JobFilter) =>
  filter === 'all' || job.kind === filter || jobStateKey(job.state) === filter

/** A provider job (`changes:tmdb`) is keyed by the provider, not a library. */
export const providerOf = (job: Job): string | undefined =>
  job.key.startsWith('changes:') ? job.key.slice('changes:'.length) : undefined

/** What a job runs on: its library, "TMDB changes" for a provider job, else a removed library. */
export function jobTarget(job: Job, library: Library | undefined): string {
  if (library) return library.name
  const provider = providerOf(job)
  return provider ? `${provider.toUpperCase()} changes` : 'Removed library'
}

export const jobTitle = (row: JobRow) => `${KIND_WORD[row.job.kind]} · ${jobTarget(row.job, row.library)}`

/** When a job started; a queued job has not, so it shows when it was queued. */
export const jobStart = (job: Job): string => job.started_at ?? job.created_at

/** Elapsed seconds; a running job counts up to `now`. */
export function elapsedSeconds(job: Job, now: Date): number {
  const end = job.finished_at ? new Date(job.finished_at).getTime() : now.getTime()
  return Math.max(0, Math.round((end - new Date(jobStart(job)).getTime()) / 1000))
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

/** Where a job's progress stands, in words and, once there is a count, a bar. */
export interface ProgressView {
  /** "Walking files · 120 found". */
  text: string
  /** Set from the task counters (scan probing, metadata); the walk knows no total, so it has none. */
  bar?: { done: number; total: number }
}

/** A running job's progress. A scan is first the walk (words and a found count, no bar), then its task counters;
    a metadata job reports its own done and total. `undefined` before the job has reported anything. */
export function progressView(job: Job): ProgressView | undefined {
  const p = job.progress
  const t = job.tasks
  if (p && 'phase' in p) {
    if (p.phase === 'walking') return { text: `Walking files · ${num(p.found)} found` }
    if (p.phase === 'cleaning') return { text: `Cleaning up · ${num(p.found)} files found` }
  }
  if (p && 'done' in p) return p.total > 0 ? { text: `${num(p.done)} of ${num(p.total)} matched`, bar: { done: p.done, total: p.total } } : { text: 'Matching metadata' }
  if (job.kind === 'scan' && t.total > 0) {
    const failed = t.failed > 0 ? ` · ${num(t.failed)} failed` : ''
    return { text: `Probing · ${num(t.done)} of ${num(t.total)} done${failed}`, bar: { done: t.done, total: t.total } }
  }
  if (t.total > 0) return { text: `${num(t.done)} of ${num(t.total)} tasks done`, bar: { done: t.done, total: t.total } }
  return undefined
}

/** How a priority reads. `requested` is what an admin asked for. */
export const PRIORITY_LABEL: Record<Job['priority'], string> = {
  requested: 'Requested',
  normal: 'Normal',
  background: 'Background',
  idle: 'Idle',
}
/** Highest first, the order the queue view lists them in. */
export const PRIORITIES: Job['priority'][] = ['requested', 'normal', 'background', 'idle']
