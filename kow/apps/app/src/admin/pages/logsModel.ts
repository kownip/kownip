import type { LogRow, LogStatus } from '../api/queries/logs'

/** A size in bytes as text: "512 KB", "3.4 MB". */
export function bytes(n: number): string {
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`
  if (n < 1024 ** 3) return `${(n / 1024 / 1024).toFixed(1)} MB`
  return `${(n / 1024 ** 3).toFixed(2)} GB`
}

/** An age in seconds as text: "48 hours", "14 days". */
export function age(seconds: number): string {
  const hours = Math.round(seconds / 3600)
  if (hours < 48) return hours === 1 ? '1 hour' : `${hours} hours`
  return `${Math.round(hours / 24)} days`
}

const LEVEL_LABEL: Record<LogRow['level'], string> = { trace: 'Trace', debug: 'Debug', info: 'Info', warn: 'Warning', error: 'Error' }
export const levelLabel = (level: LogRow['level']) => LEVEL_LABEL[level]

/** A row's time with seconds, in local time: "2026-11-20 14:03:07". */
export function rowTime(iso: string): string {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  const p = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

/** The facts of the status panel, as name and value. */
export function statusLines(status: LogStatus): [string, string][] {
  if (!status.stored) return [['Stored log', 'Off. The server could not open logs.db.']]
  const lines: [string, string][] = [
    ['Disk use', `${bytes(status.used_bytes)} of ${bytes(status.max_bytes)}`],
    [
      'Kept for',
      `debug ${age(status.max_age_seconds.low)}, info ${age(status.max_age_seconds.normal)}, warnings and errors ${age(status.max_age_seconds.high)}`,
    ],
  ]
  if (status.last_purge) {
    const removed = status.last_purge.by_age + status.last_purge.by_size
    lines.push(['Last clean-up', `${new Date(status.last_purge.at).toLocaleString()}, ${removed} rows removed`])
  }
  if (status.dropped > 0) lines.push(['Not stored', `${status.dropped} rows since the server started, because too many came at once`])
  if (!status.file) lines.push(['Log file', 'Off. The server could not write its log folder.'])
  return lines
}
