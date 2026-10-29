import type { ServerSetting, SettingValue } from '../api/client'

/** moss lists its settings and grows the list, so KOW reads the list and only decides where a key is
    shown. A key it does not know lands in `maintenance`, with a label made from its name. */
export type SettingArea = 'general' | 'libraries' | 'playback' | 'metadata' | 'transcoding' | 'server' | 'maintenance'

export const AREAS: { id: SettingArea; title: string; about: string }[] = [
  { id: 'general', title: 'General', about: 'How KOW looks and behaves in this browser. These are not moss settings.' },
  { id: 'libraries', title: 'Libraries', about: 'How moss reads and organises your libraries.' },
  { id: 'playback', title: 'Playback', about: 'Limits on transcoding and viewers, and how long a playback link stays valid.' },
  { id: 'metadata', title: 'Metadata', about: 'Where moss looks up titles, and the keys it uses. Secrets are never sent to KOW; it only says whether one is configured.' },
  { id: 'transcoding', title: 'Transcoding', about: 'How moss runs FFmpeg and cuts segments.' },
  { id: 'server', title: 'Server', about: 'Where moss listens and keeps its data. These are fixed when moss starts.' },
  { id: 'maintenance', title: 'Maintenance', about: 'Jobs, logging, and settings this version of KOW has no section for.' },
]

/** Which tab a moss key is shown in. `MOSS_` is stripped first. An unknown key goes to `maintenance`. */
export function areaOf(setting: Pick<ServerSetting, 'key'>): Exclude<SettingArea, 'general' | 'libraries'> {
  const name = setting.key.replace(/^MOSS_/, '')
  if (/^(TRANSCODE_MAX_STREAMS|TRANSCODE_WORK_DIR)$/.test(name) || /^(PLAYBACK_|SESSION_)/.test(name)) return 'playback'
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

/** `MOSS_JOB_LOG_ENTRIES` becomes "Job log entries". */
export function settingLabel(key: string): string {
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
