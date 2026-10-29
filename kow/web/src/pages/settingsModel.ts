import type { ServerSetting, SettingValue } from '../api/client'

/** moss lists its settings and grows the list, so KOW reads the list and only decides where a key is
    shown. A key it does not know lands in `other`, with a label made from its name. */
export type SettingGroup = 'jobs' | 'playback' | 'logging' | 'server' | 'keys' | 'other'

export const GROUPS: { id: SettingGroup; title: string; about: string }[] = [
  { id: 'jobs', title: 'Jobs', about: 'How many scans and metadata refreshes run at once, and how much of each job’s log moss keeps.' },
  { id: 'playback', title: 'Playback', about: 'Limits on transcoding and viewers, and how long a playback link stays valid.' },
  { id: 'logging', title: 'Logging', about: 'How much moss writes to its own log.' },
  { id: 'server', title: 'Server', about: 'Where moss listens and keeps its data. These are fixed when moss starts.' },
  { id: 'keys', title: 'Keys', about: 'Secrets are never sent to KOW. It only says whether one is configured.' },
  { id: 'other', title: 'Other', about: 'Settings this version of KOW has no section for.' },
]

export function groupOf(setting: Pick<ServerSetting, 'key' | 'type'>): SettingGroup {
  if (setting.type === 'secret') return 'keys'
  const name = setting.key.replace(/^MOSS_/, '')
  if (name.startsWith('JOB_')) return 'jobs'
  if (/^(TRANSCODE_|PLAYBACK_|SEGMENT_|FFMPEG_)/.test(name)) return 'playback'
  if (name.startsWith('LOG_')) return 'logging'
  if (/^(HTTP_|DATA_|DB_)/.test(name)) return 'server'
  return 'other'
}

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
