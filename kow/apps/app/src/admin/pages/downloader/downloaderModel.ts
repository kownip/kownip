/* What the Downloader page says about the snapshot: the words, the sums and the order. No React here. */
import { bytes, duration } from '../acquisition/queueModel'
import type { StatusTone } from '../acquisition/queueModel'
import { MIN_SPEED_LIMIT, type TorrentJob, type UsenetJob, type UsenetServer, type UsenetSnapshot } from '../../api/queries/downloader'

/** `10 MB`, not `10.0 MB`. */
const plain = (text: string) => text.replace(/\.0 /, ' ')

/** `12.4 MB/s`, `0 B/s`. */
export const rate = (n: number) => `${plain(bytes(n))}/s`

/** The pause menu: the minutes each entry pauses for. */
export const PAUSE_CHOICES: { minutes: number; label: string }[] = [
  { minutes: 5, label: '5 min' },
  { minutes: 15, label: '15 min' },
  { minutes: 30, label: '30 min' },
  { minutes: 60, label: '1 h' },
  { minutes: 180, label: '3 h' },
]

/** The longest pause the API takes (24 h). */
export const MAX_PAUSE_MINUTES = 1440

/** The speed limit menu, in MB/s. */
export const LIMIT_CHOICES_MB = [1, 5, 10, 25, 50]

export const MB = 1_000_000

/** The smallest limit a field takes, in MB/s. A limit below the API's minimum (100 KiB/s, 0.1024 MB/s) is sent as that minimum. */
export const MIN_LIMIT_MB = 0.1

/** The most a field takes, in MB/s: more than any connection gives. */
export const MAX_LIMIT_MB = 100_000

/** A limit typed in MB/s as the bytes per second the API takes. */
export const limitBytes = (mb: number) => Math.max(MIN_SPEED_LIMIT, Math.round(mb * MB))

/** What the limit button says. */
export const limitLabel = (limit: number | null) => (limit == null ? 'No limit' : `Limit ${rate(limit)}`)

/** The clock time a pause ends, in the person's own format. */
export const clock = (iso: string) => new Date(iso).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })

/** `Paused · resumes 14:05`, or `Paused` when only a person resumes it. */
export const pausedText = (u: Pick<UsenetSnapshot, 'resume_at'>) => (u.resume_at ? `Paused · resumes ${clock(u.resume_at)}` : 'Paused')

/** A job the engine still works on. */
export const isActive = (job: Pick<UsenetJob, 'state'>) => job.state === 'waiting' || job.state === 'checking' || job.state === 'downloading'

/** Nothing runs: not paused, no job open, no bytes moving. */
export const isIdle = (u: UsenetSnapshot) => !u.paused && u.rate_bytes_per_second === 0 && !u.jobs.some(isActive)

/** `4.6 GB · 12 min` for the cell that is captioned Left, or null when nothing is left. */
export function leftText(u: Pick<UsenetSnapshot, 'remaining_bytes' | 'eta_seconds'>): string | null {
  if (u.remaining_bytes <= 0) return null
  return [plain(bytes(u.remaining_bytes)), u.eta_seconds != null ? duration(u.eta_seconds) : ''].filter(Boolean).join(' · ')
}

/** The working folder cannot hold what is left to download. */
export const lowOnSpace = (u: Pick<UsenetSnapshot, 'free_bytes' | 'remaining_bytes'>) => u.free_bytes != null && u.free_bytes < u.remaining_bytes

// --- the queue -----------------------------------------------------------------

/** The percent of a job's bytes that are on disk, or null while its size is not known. */
export function jobPercent(job: Pick<UsenetJob, 'state' | 'total_bytes' | 'remaining_bytes'>): number | null {
  if (job.state === 'completed') return 100
  if (!job.total_bytes) return null
  const done = job.total_bytes - (job.remaining_bytes ?? job.total_bytes)
  return Math.min(100, Math.max(0, Math.floor((done / job.total_bytes) * 100)))
}

/** The step of a check as a person reads it: `Par2` is PAR2, and the step that is only called Checking adds nothing. */
const stepLabel = (step: string | null) => (!step || step.toLowerCase() === 'checking' ? '' : step.toLowerCase() === 'par2' ? 'PAR2' : step)

/** The word of a job's state and its tone. A check names the step it is on (`Checking · PAR2`), and a job that waits says so. */
export function jobWord(job: Pick<UsenetJob, 'state' | 'step'>): { word: string; tone: StatusTone } {
  switch (job.state) {
    case 'waiting': return { word: 'Waiting', tone: 'warning' }
    case 'checking': return { word: ['Checking', stepLabel(job.step)].filter(Boolean).join(' · '), tone: 'muted' }
    case 'downloading': return { word: 'Downloading', tone: 'positive' }
    case 'completed': return { word: 'Done', tone: 'muted' }
    case 'failed': return { word: 'Failed', tone: 'negative' }
  }
}

/** The percent shown beside the word: the step's while a job is checked, else the bytes'. */
export const jobStatePercent = (job: UsenetJob): number | null => (job.state === 'checking' ? job.step_percent : null)

/** Seconds left of an open job, null when it has no estimate or is not working. */
export const jobEta = (job: UsenetJob): number | null => (job.state === 'downloading' ? job.eta_seconds : null)

/** The jobs in table order: the open ones first, then the finished, each group in the order the API gave. */
export function orderedJobs(jobs: UsenetJob[]): UsenetJob[] {
  return [...jobs.filter(isActive), ...jobs.filter((j) => !isActive(j))]
}

// --- the servers ---------------------------------------------------------------

/** The state of a server as a word and a pill tone. */
export const SERVER_STATE: Record<UsenetServer['state'], { word: string; tone: 'positive' | 'neutral' | 'warning' | 'negative' | 'running' }> = {
  connected: { word: 'Connected', tone: 'positive' },
  connecting: { word: 'Connecting', tone: 'running' },
  idle: { word: 'Idle', tone: 'neutral' },
  error: { word: "Can't connect", tone: 'negative' },
  disabled: { word: 'Off', tone: 'neutral' },
}

/** `12 of 25 in use`. */
export const connectionsText = (c: UsenetServer['connections']) => `${c.busy} of ${c.limit} in use`

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`

/** One line for each account (a host and a user name) that more than one server signs in to: the providers count the
    connections of all those servers together, so the sum is what the account's limit has to cover. */
export function sharedAccounts(servers: { name: string; host: string; username: string; connections: number }[]): { key: string; text: string }[] {
  const groups = new Map<string, typeof servers>()
  for (const server of servers) {
    const key = `${server.host.toLowerCase()}|${server.username}`
    groups.set(key, [...(groups.get(key) ?? []), server])
  }
  return [...groups.entries()]
    .filter(([, group]) => group.length > 1)
    .map(([key, group]) => ({ key, text: `${group[0]!.name}: ${plural(group.reduce((sum, s) => sum + s.connections, 0), 'connection')} across ${group.length} servers` }))
}

/** `1,204,311`. */
export const count = (n: number) => n.toLocaleString('en-GB')

// --- the torrents ----------------------------------------------------------------

export function torrentWord(state: TorrentJob['state']): { word: string; tone: StatusTone } {
  switch (state) {
    case 'checking': return { word: 'Checking', tone: 'muted' }
    case 'downloading': return { word: 'Downloading', tone: 'positive' }
    case 'seeding': return { word: 'Seeding', tone: 'muted' }
    case 'paused': return { word: 'Paused', tone: 'warning' }
    case 'completed': return { word: 'Done', tone: 'muted' }
    case 'failed': return { word: 'Failed', tone: 'negative' }
  }
}

/** `1.50`; empty while no ratio is known. */
export const ratioText = (ratio: number | null) => (ratio == null ? '' : ratio.toFixed(2))
