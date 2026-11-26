import type { components } from '@kow/shared'
import type { Job, Library, LibraryCounts } from '../api/client'

export type ScanResult = components['schemas']['ScanResult']
export type MetadataResult = components['schemas']['MetadataResult']
export type StatusKind = 'running' | 'new' | 'failed' | 'healthy' | 'ok'

/** One row of the live libraries table: the library, its state and the jobs that decide them. */
export interface LibraryRow {
  lib: Library
  kind: StatusKind
  running: Job | undefined
  scan: Job | undefined
}

/** What a library holds, in the words the table uses. moss calls a show library `shows`. */
export const KIND_LABEL: Record<Library['kind'], string> = { movies: 'Movies', shows: 'Shows' }

/** Narrow a job result by its shape; the drawer reads counts from the matching variant. */
export const isScanResult = (r: Job['result']): r is ScanResult => !!r && 'added' in r
// An RSS sync result also has `matched`, but not `skipped`.
export const isMetadataResult = (r: Job['result']): r is MetadataResult => !!r && 'matched' in r && 'skipped' in r

/** Scan intervals offered in the forms; 0 is manual only. */
export const INTERVAL_OPTIONS: [number, string][] = [
  [0, 'Manual'],
  [3600, '1 h'],
  [21600, '6 h'],
  [43200, '12 h'],
  [86400, '24 h'],
]

/** The schedule text of a library: its `scan_schedule`, or the interval as a duration for a moss that predates it. */
export function scheduleOf(lib: Pick<Library, 'scan_interval_s' | 'scan_schedule'>): string {
  if (lib.scan_schedule) return lib.scan_schedule
  const n = lib.scan_interval_s
  if (n <= 0) return 'manual'
  return n % 3600 === 0 ? `${n / 3600}h` : n % 60 === 0 ? `${n / 60}m` : `${n}s`
}

/** Scan interval from seconds. 0 means manual only (API.md). */
export function formatInterval(seconds: number): string {
  if (seconds <= 0) return 'Manual'
  if (seconds % 3600 === 0) return `${seconds / 3600} h`
  if (seconds % 60 === 0) return `${seconds / 60} min`
  return `${seconds} s`
}

/** Bytes in binary units with one decimal: "812 B", "4.3 GB", "1.2 TB". */
export function formatBytes(bytes: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB']
  let value = Math.max(0, bytes)
  let i = 0
  while (value >= 1024 && i < units.length - 1) {
    value /= 1024
    i++
  }
  return i === 0 ? `${value} B` : `${value.toFixed(1)} ${units[i]}`
}

const pad = (n: number) => String(n).padStart(2, '0')
export const hm = (d: Date) => `${pad(d.getHours())}:${pad(d.getMinutes())}`
export const hms = (d: Date) => `${hm(d)}:${pad(d.getSeconds())}`

const sameDay = (a: Date, b: Date) => a.toDateString() === b.toDateString()

/** "Today 09:04", "Yesterday 22:10", or the date and time for anything older. */
export function when(iso: string, now: Date): string {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  const yesterday = new Date(now.getTime() - 864e5)
  const day = sameDay(d, now)
    ? 'Today'
    : sameDay(d, yesterday)
      ? 'Yesterday'
      : `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
  return `${day} ${hm(d)}`
}

export function duration(startIso: string, endIso: string): string {
  const s = Math.max(0, Math.round((new Date(endIso).getTime() - new Date(startIso).getTime()) / 1000))
  const m = Math.floor(s / 60)
  return m ? `${m} m ${pad(s % 60)} s` : `${s} s`
}

/** The most recent finished scan for a library: the latest-scan call, else the jobs list. */
export function lastFinishedScan(libraryId: string, latest: Job | null | undefined, jobs: Job[]): Job | undefined {
  const finished = (j: Job) => j.kind === 'scan' && j.key === libraryId && j.state !== 'running' && !!j.result
  const pool = [...(latest ? [latest] : []), ...jobs].filter(finished)
  pool.sort((a, b) => (b.finished_at ?? '').localeCompare(a.finished_at ?? ''))
  return pool[0]
}

export function runningJob(libraryId: string, jobs: Job[]): Job | undefined {
  return jobs.find((j) => j.key === libraryId && j.state === 'running')
}

/** The library's state. `healthy` needs known counts: with none, a scanned library stays `ok`. */
export function statusOf(
  lib: Library,
  jobs: Job[],
  scan: Job | undefined,
  counts?: Pick<LibraryCounts, 'unmatched' | 'unprobed'>,
): StatusKind {
  if (runningJob(lib.id, jobs)) return 'running'
  if (!lib.last_scan_at) return 'new'
  const r = scan?.result
  if (isScanResult(r) && r.failed.length) return 'failed'
  const waiting = jobs.some((j) => j.key === lib.id && j.kind !== 'reindex' && ['queued', 'running', 'paused'].includes(j.state))
  if (counts && !waiting && counts.unmatched === 0 && counts.unprobed === 0) return 'healthy'
  return 'ok'
}
