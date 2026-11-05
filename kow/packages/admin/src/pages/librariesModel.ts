import type { Job, Library, LibraryCounts } from '../api/client'

export type ScanResult = Extract<NonNullable<Job['result']>, { added: number }>
export type MetadataResult = Extract<NonNullable<Job['result']>, { matched: number }>
export type StatusKind = 'running' | 'new' | 'failed' | 'ok'

/** One row of the live libraries table: the library, its state and the jobs that decide them. */
export interface LibraryRow {
  lib: Library
  kind: StatusKind
  running: Job | undefined
  scan: Job | undefined
}

/** What a library holds, in the words the table uses. moss calls a show library `shows`. */
export const KIND_LABEL: Record<Library['kind'], string> = { movies: 'Movies', shows: 'Shows' }

/** Every column the unified table can sort by; the actions column has none. */
export type SortKey =
  | 'name'
  | 'kind'
  | 'items'
  | 'seasons'
  | 'episodes'
  | 'size'
  | 'unmatched'
  | 'unprobed'
  | 'added'
  | 'last'
  | 'progress'
  | 'state'

/** The table opens sorted here; DataTable owns the live sort. */
export const DEFAULT_SORT: { key: SortKey; dir: 'asc' | 'desc' } = { key: 'name', dir: 'asc' }

/** Issues come first when sorting ascending, so the table opens on the rows that need a look. */
const STATE_RANK: Record<StatusKind, number> = { running: 0, failed: 1, new: 2, ok: 3 }

/** The running job's own percentage, or nothing when there is no job to measure. */
function progressPct(job: Job | undefined): number | undefined {
  const p = job?.progress
  if (!p) return undefined
  if ('phase' in p) {
    if (p.phase !== 'probing' || p.to_probe <= 0) return 0
    return p.probed / p.to_probe
  }
  if (p.total <= 0) return 0
  return p.done / p.total
}

/** A row's value in a column. `undefined` is the dashes: no counts, no scan, no job, no data. */
export function librarySortValue(row: LibraryRow, counts: Map<string, LibraryCounts>, key: SortKey) {
  const c = counts.get(row.lib.id)
  switch (key) {
    case 'name':
      return row.lib.name.toLowerCase()
    case 'kind':
      return KIND_LABEL[row.lib.kind]
    case 'items':
      return row.lib.kind === 'movies' ? c?.movies : c?.series
    case 'episodes':
      return row.lib.kind === 'shows' ? c?.episodes : undefined
    case 'unmatched':
      return c?.unmatched
    case 'unprobed':
      return c?.unprobed
    case 'seasons':
      return row.lib.kind === 'shows' ? c?.seasons : undefined
    case 'size':
      return c?.size_bytes
    case 'added': {
      const t = Date.parse(row.lib.created_at)
      return Number.isNaN(t) ? undefined : t
    }
    case 'last': {
      if (!row.lib.last_scan_at) return undefined
      const t = Date.parse(row.lib.last_scan_at)
      return Number.isNaN(t) ? undefined : t
    }
    case 'progress':
      return progressPct(row.running)
    case 'state':
      return STATE_RANK[row.kind]
  }
}

/** Narrow a job result by its shape; the drawer reads counts from the matching variant. */
export const isScanResult = (r: Job['result']): r is ScanResult => !!r && 'added' in r
export const isMetadataResult = (r: Job['result']): r is MetadataResult => !!r && 'matched' in r

/** Scan intervals offered in the forms; 0 is manual only. */
export const INTERVAL_OPTIONS: [number, string][] = [
  [0, 'Manual'],
  [3600, '1 h'],
  [21600, '6 h'],
  [43200, '12 h'],
  [86400, '24 h'],
]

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

export function statusOf(lib: Library, jobs: Job[], scan: Job | undefined): StatusKind {
  if (runningJob(lib.id, jobs)) return 'running'
  if (!lib.last_scan_at) return 'new'
  const r = scan?.result
  if (isScanResult(r) && r.failed.length) return 'failed'
  return 'ok'
}
