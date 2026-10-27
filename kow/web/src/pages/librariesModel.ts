import type { Job, Library } from '../api/client'

export type ScanResult = Extract<NonNullable<Job['result']>, { added: number }>
export type MetadataResult = Extract<NonNullable<Job['result']>, { matched: number }>
export type StatusKind = 'running' | 'new' | 'failed' | 'ok'

export const isScanResult = (r: Job['result']): r is ScanResult => !!r && 'added' in r
export const isMetadataResult = (r: Job['result']): r is MetadataResult => !!r && 'matched' in r

/** Scan interval from seconds. 0 means manual only (API.md). */
export function formatInterval(seconds: number): string {
  if (seconds <= 0) return 'Manual'
  if (seconds % 3600 === 0) return `${seconds / 3600} h`
  if (seconds % 60 === 0) return `${seconds / 60} min`
  return `${seconds} s`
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

export interface Bar {
  left: number
  width: number
  kind: 'scan' | 'meta' | 'fail'
  label: string
}

export const STRIP_HOURS = 12

/** Jobs of the last 12 hours as bars, in percent of the strip, plus where "now" sits (100). */
export function stripBars(libraryId: string, jobs: Job[], now: Date): Bar[] {
  const end = now.getTime()
  const start = end - STRIP_HOURS * 36e5
  const frac = (t: number) => Math.min(1, Math.max(0, (t - start) / (end - start))) * 100
  const bars: Bar[] = []
  for (const j of jobs) {
    if (j.key !== libraryId) continue
    const from = new Date(j.started_at).getTime()
    const to = j.finished_at ? new Date(j.finished_at).getTime() : end
    if (Number.isNaN(from) || to < start) continue
    const r = j.result
    const failed = isScanResult(r) && r.failed.length > 0
    const left = frac(from)
    bars.push({
      left,
      width: frac(to) - left,
      kind: j.kind === 'metadata' ? 'meta' : failed ? 'fail' : 'scan',
      label: `${j.kind === 'scan' ? 'Scan' : 'Metadata'} ${hm(new Date(from))} to ${j.finished_at ? hm(new Date(to)) : 'now'}`,
    })
  }
  return bars
}
