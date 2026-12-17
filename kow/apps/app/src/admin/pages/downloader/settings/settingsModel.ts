/* What the Downloader's settings forms say: the values of each section as a form holds them, what a form sends, and
   what it refuses before it sends. No React here. */
import type { DownloaderSettings } from '../../../api/queries/downloader'
import { MAX_LIMIT_MB, MB, MIN_LIMIT_MB, limitBytes } from '../downloaderModel'

type Problems<F> = Partial<Record<keyof F, string>>

/** The field a refusal from the server names (`fast_start_bytes`), so the form shows it under that field. */
export const fieldOf = (error: unknown): string | undefined => (error as { details?: { field?: string } } | undefined)?.details?.field

// --- general: the speed limit ------------------------------------------------------

export interface GeneralForm { limited: boolean; mb: string }

/** `2.5`, `0.1`: a limit in MB/s as text, two decimals at most. */
const mbText = (bytes: number) => String(Math.round((bytes / MB) * 100) / 100)

export const generalOf = (s: DownloaderSettings): GeneralForm => ({
  limited: s.speed_limit_bytes_per_second != null,
  mb: s.speed_limit_bytes_per_second != null ? mbText(s.speed_limit_bytes_per_second) : '',
})

export function generalProblems(form: GeneralForm): Problems<GeneralForm> {
  if (!form.limited) return {}
  const mb = Number(form.mb.replace(',', '.'))
  if (!form.mb.trim() || !Number.isFinite(mb)) return { mb: 'Type a speed in MB/s.' }
  if (mb < MIN_LIMIT_MB) return { mb: `Use ${MIN_LIMIT_MB} MB/s or more. For no limit, turn the limit off.` }
  if (mb > MAX_LIMIT_MB) return { mb: 'That is more than any connection gives.' }
  return {}
}

export const generalPart = (form: GeneralForm): Pick<DownloaderSettings, 'speed_limit_bytes_per_second'> => ({
  speed_limit_bytes_per_second: form.limited ? limitBytes(Number(form.mb.replace(',', '.'))) : null,
})

// --- downloads: how a release is checked and repaired -------------------------------

export type DownloadsForm = Pick<DownloaderSettings, 'verify' | 'repair' | 'on_unhealthy'>

export const downloadsOf = (s: DownloaderSettings): DownloadsForm => ({ verify: s.verify, repair: s.repair, on_unhealthy: s.on_unhealthy })

/** One plain line for each choice of the article check. */
export const VERIFY_CHOICES: { value: DownloadsForm['verify']; label: string; hint: string }[] = [
  { value: 'header', label: 'Header', hint: 'Checks the first article of each file and imports at once. The health check reads the rest after.' },
  { value: 'full', label: 'Full', hint: 'Checks every article of every playable file before it imports. Slower to start, safer.' },
]

/** One plain line for each choice of what happens to a broken file. */
export const UNHEALTHY_CHOICES: { value: DownloadsForm['on_unhealthy']; label: string; hint: string }[] = [
  { value: 'research', label: 'Search again', hint: 'Blocks the release, deletes the file and searches for another release.' },
  { value: 'remove', label: 'Remove it', hint: 'Blocks the release and deletes the file. No new search.' },
  { value: 'nothing', label: 'Leave it', hint: 'Keeps the file and only writes a line to the history.' },
]

// --- streaming: fast start and download ahead ----------------------------------------

export const GB = 1_000_000_000
export const MIB = 1024 * 1024

/** The ranges of the API, so a form can refuse a number before it sends it. */
export const RANGES = {
  fast_start_max_age_days: [0, 365],
  prefetch_connections: [1, 8],
  prefetch_hover_dwell_ms: [0, 3000],
  prefetch_per_minute: [1, 300],
} as const

/** The size fields hold bytes, the others the text of what is typed. */
export interface StreamingForm {
  fast_start: boolean
  fast_start_bytes: number
  fast_start_head_bytes: number
  fast_start_tail_bytes: number
  fast_start_max_age_days: string
  prefetch_continue: boolean
  prefetch_next_episode: boolean
  prefetch_hover: boolean
  prefetch_title_open: boolean
  prefetch_connections: string
  prefetch_hover_dwell_ms: string
  prefetch_per_minute: string
}

export function streamingOf(s: DownloaderSettings): StreamingForm {
  const { fast_start: f, prefetch: p } = s
  return {
    fast_start: f.fast_start,
    fast_start_bytes: f.fast_start_bytes,
    fast_start_head_bytes: f.fast_start_head_bytes,
    fast_start_tail_bytes: f.fast_start_tail_bytes,
    fast_start_max_age_days: String(f.fast_start_max_age_days),
    prefetch_continue: p.prefetch_continue,
    prefetch_next_episode: p.prefetch_next_episode,
    prefetch_hover: p.prefetch_hover,
    prefetch_title_open: p.prefetch_title_open,
    prefetch_connections: String(p.prefetch_connections),
    prefetch_hover_dwell_ms: String(p.prefetch_hover_dwell_ms),
    prefetch_per_minute: String(p.prefetch_per_minute),
  }
}

/** The numbers that are typed, by field, that are not a whole number in their range. */
export function streamingProblems(form: StreamingForm): Problems<StreamingForm> {
  const problems: Problems<StreamingForm> = {}
  for (const [field, [min, max]] of Object.entries(RANGES) as [keyof typeof RANGES, readonly [number, number]][]) {
    const text = form[field].trim()
    const n = Number(text)
    if (!text || !Number.isInteger(n) || n < min || n > max) problems[field] = `Use a whole number from ${min} to ${max}.`
  }
  return problems
}

export const streamingPart = (form: StreamingForm): Pick<DownloaderSettings, 'fast_start' | 'prefetch'> => ({
  fast_start: {
    fast_start: form.fast_start,
    fast_start_bytes: form.fast_start_bytes,
    fast_start_head_bytes: form.fast_start_head_bytes,
    fast_start_tail_bytes: form.fast_start_tail_bytes,
    fast_start_max_age_days: Number(form.fast_start_max_age_days),
  },
  prefetch: {
    prefetch_continue: form.prefetch_continue,
    prefetch_next_episode: form.prefetch_next_episode,
    prefetch_hover: form.prefetch_hover,
    prefetch_title_open: form.prefetch_title_open,
    prefetch_connections: Number(form.prefetch_connections),
    prefetch_hover_dwell_ms: Number(form.prefetch_hover_dwell_ms),
    prefetch_per_minute: Number(form.prefetch_per_minute),
  },
})
