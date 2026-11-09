import type { ServerSetting, SettingValue } from '../api/client'

/** moss lists its settings and grows the list, so KOW reads the list and only decides where a key is
    shown. A key it does not know lands in `maintenance`, with a label made from its name. */
export type SettingArea = 'general' | 'libraries' | 'playback' | 'metadata' | 'tasks' | 'transcoding' | 'server' | 'maintenance'

export const AREAS: { id: SettingArea; title: string; about: string }[] = [
  { id: 'general', title: 'General', about: 'How KOW looks and behaves in this browser. These are not moss settings.' },
  { id: 'libraries', title: 'Libraries', about: 'How moss reads and organises your libraries.' },
  { id: 'playback', title: 'Playback', about: 'Limits on transcoding and viewers, and how long a playback link stays valid.' },
  { id: 'metadata', title: 'Metadata', about: 'Where moss looks up titles, and the keys it uses. Secrets are never sent to KOW; it only says whether one is configured.' },
  { id: 'tasks', title: 'Tasks', about: 'How many background tasks run at once, how long finished jobs and their logs are kept, and how fast moss may ask TMDB.' },
  { id: 'transcoding', title: 'Transcoding', about: 'How moss runs FFmpeg and cuts segments.' },
  { id: 'server', title: 'Server', about: 'Where moss listens and keeps its data. These are fixed when moss starts.' },
  { id: 'maintenance', title: 'Maintenance', about: 'Jobs, logging, and settings this version of KOW has no section for.' },
]

/** Which tab a moss key is shown in. `MOSS_` is stripped first. An unknown key goes to `maintenance`. */
export function areaOf(setting: Pick<ServerSetting, 'key'>): Exclude<SettingArea, 'general' | 'libraries'> {
  const name = setting.key.replace(/^MOSS_/, '')
  if (/^(TRANSCODE_MAX_STREAMS|TRANSCODE_WORK_DIR)$/.test(name) || /^(PLAYBACK_|SESSION_)/.test(name)) return 'playback'
  if (/^TMDB_(RATE|BURST|TASK_SHARE)$/.test(name) || /^(TASK_|JOB_)/.test(name)) return 'tasks'
  if (name.startsWith('TMDB_')) return 'metadata'
  if (/^(TRANSCODE_|SEGMENT_|FFMPEG_)/.test(name)) return 'transcoding'
  if (/^(HTTP_|DATA_|DB_|SIGNING_)/.test(name)) return 'server'
  return 'maintenance'
}

/** Keys shown when the Advanced switch is off. Everything else, including an unknown key, is advanced. */
export const BASIC_KEYS: ReadonlySet<string> = new Set(['MOSS_TMDB_API_KEY', 'MOSS_TRANSCODE_WORK_DIR', 'MOSS_TRANSCODE_MAX_STREAMS'])

/** moss's `advanced` flag wins when it sends one; otherwise a key is advanced unless it is in BASIC_KEYS. */
export const isAdvanced = (setting: Pick<ServerSetting, 'key' | 'advanced'>): boolean =>
  setting.advanced ?? !BASIC_KEYS.has(setting.key)

const WORDS: Record<string, string> = {
  TTL: 'TTL', DB: 'database', DSN: 'DSN', HTTP: 'HTTP', TMDB: 'TMDB', API: 'API', FFMPEG: 'FFmpeg',
  MS: '(ms)', ADDR: 'address', DIR: 'folder', DRIVER: 'driver',
}

/** Settings whose key does not read well as a sentence. Everything else is made from its key. */
const LABELS: Record<string, string> = {
  MOSS_TASK_WORKERS: 'Background workers',
  MOSS_TASK_DISK_SLOTS: 'Disk tasks at once',
  MOSS_TASK_CPU_SLOTS: 'CPU tasks at once',
  MOSS_TASK_TMDB_SLOTS: 'TMDB tasks at once',
  MOSS_TASK_AGE_AFTER: 'Raise waiting background tasks after',
  MOSS_JOB_KEEP: 'Finished jobs kept',
  MOSS_JOB_MAX_AGE: 'Keep finished jobs for',
  MOSS_JOB_LOG_MAX_AGE: 'Keep job logs for',
  MOSS_TMDB_RATE: 'TMDB requests per second',
  MOSS_TMDB_BURST: 'TMDB burst size',
  MOSS_TMDB_TASK_SHARE: 'TMDB share for background lookups (%)',
}

/** `MOSS_TASK_WORKERS` becomes "Background workers"; a key without a label is spelled out ("Job log entries"). */
export function settingLabel(key: string): string {
  const known = LABELS[key]
  if (known) return known
  const words = key.replace(/^MOSS_/, '').split('_').map((w) => WORDS[w] ?? w.toLowerCase())
  const text = words.join(' ')
  return text.charAt(0).toUpperCase() + text.slice(1)
}

const DURATION = /^(\d+(\.\d+)?(ns|us|µs|ms|s|m|h))+$/

export type Parsed = { ok: true; value: SettingValue } | { ok: false; message: string }

/** Read what was typed. moss still has the last word; this only catches what is plainly wrong. */
export function parseDraft(setting: ServerSetting, draft: string): Parsed {
  const text = draft.trim()
  if (setting.type === 'integer') {
    if (!/^\d+$/.test(text)) return { ok: false, message: 'Enter a whole number.' }
    const n = Number(text)
    if (setting.minimum !== undefined && n < setting.minimum) {
      return { ok: false, message: `Must be at least ${setting.minimum}.` }
    }
    return { ok: true, value: n }
  }
  if (setting.type === 'duration') {
    if (!DURATION.test(text)) return { ok: false, message: 'Use a duration such as 30m or 6h.' }
    return { ok: true, value: text }
  }
  return { ok: true, value: text }
}

export const draftOf = (setting: ServerSetting) => String(setting.value ?? '')

/** Where the value in effect comes from, in words. */
export const SOURCE_LABEL = { stored: 'Set in KOW', env: 'From environment', default: 'Default' } as const
