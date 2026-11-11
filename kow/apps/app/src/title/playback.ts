import { mockMessage, request, type components } from '@kow/shared'
import { codecsFor, playbackProbe } from './capabilities'
import { DemoError, demoProgress, isDemo } from './demo'

export type Progress = Pick<components['schemas']['Progress'], 'position_ms' | 'duration_ms' | 'watched'> & Partial<Pick<components['schemas']['Progress'], 'item_id' | 'updated_at'>>

const codecs = codecsFor(playbackProbe())

/** What this browser decodes, sent with the playback request so moss can remux or transcode to fit. */
export const PROFILE = {
  protocols: ['hls'],
  packagers: ['mpegts', 'fmp4'],
  video_codecs: codecs.video,
  audio_codecs: codecs.audio,
} satisfies components['schemas']['ClientProfile']

/** Where a play request starts: the saved position, or the beginning. */
export function resumeAt(progress: Progress | null): number {
  if (!progress || progress.watched) return 0
  return progress.position_ms > 0 ? progress.position_ms : 0
}

/** A length of time as "1h 5m" or "31m". */
export function clock(ms: number): string {
  const s = Math.floor(ms / 1000)
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  return h > 0 ? `${h}h ${m}m` : `${m}m`
}

/** Whether a saved position is partway through: the one state that shows time left. */
export function isPartial(progress: Progress | null | undefined): progress is Progress {
  return !!progress && !progress.watched && progress.position_ms > 0 && progress.duration_ms > progress.position_ms
}

/** The viewer's choices for one play request, each optional: moss picks when it is left out. */
export interface PlayChoice {
  /** Subtitle track number to burn in. */
  burn?: number
  /** A specific file of the item, for a version other than moss's pick. */
  fileId?: string
  /** Preferred audio language, as the tracks name it ("en"). */
  audio?: string
  /** A preset that forces a transcode capped at that height; `original` (or left out) plays the file as it is. */
  quality?: Quality
  /** The viewer's pick for this stream, over what their settings say; left out, the settings decide. */
  subtitle?: SubtitlePick
}

/** Off; a specific text track; a language preference; or a picture track burned into the video. */
export type SubtitlePick = { off: true } | { track: number } | { language: string } | { burn: number }

export type Quality = components['schemas']['PlaybackRequest']['quality']
/** The presets moss accepts, best first, with the name the player shows. */
export const QUALITIES: { id: Quality; label: string }[] = [
  { id: 'original', label: 'Original' },
  { id: '1080p', label: '1080p' },
  { id: '720p', label: '720p' },
  { id: '480p', label: '480p' },
]

/** The request's own `preferences`, which win over the viewer's saved settings and the server's defaults. */
export function preferencesOf(choice: PlayChoice): { preferences?: components['schemas']['Preferences']; subtitle_track?: number; burn_subtitle?: number } {
  const sub = choice.subtitle
  const preferences: components['schemas']['Preferences'] = {
    ...(choice.audio ? { audio_languages: [choice.audio] } : {}),
    ...(sub && 'off' in sub ? { subtitle_mode: 'off' as const } : {}),
    ...(sub && 'language' in sub ? { subtitle_mode: 'on' as const, subtitle_languages: [sub.language] } : {}),
  }
  return {
    ...(Object.keys(preferences).length ? { preferences } : {}),
    ...(sub && 'track' in sub ? { subtitle_track: sub.track } : {}),
    ...(sub && 'burn' in sub ? { burn_subtitle: sub.burn } : {}),
  }
}

/** Asks moss how to play an item with the viewer's choices. */
export function requestPlayback(itemId: string, choice: PlayChoice = {}) {
  if (isDemo(itemId)) return Promise.reject(new DemoError(mockMessage('Play')))
  return request<components['schemas']['PlaybackResponse']>(`/api/v1/items/${encodeURIComponent(itemId)}/playback`, {
    method: 'POST',
    body: {
      profile: PROFILE,
      ...(choice.burn === undefined ? {} : { burn_subtitle: choice.burn }),
      ...(choice.fileId ? { file_id: choice.fileId } : {}),
      ...preferencesOf(choice),
      ...(choice.quality && choice.quality !== 'original' ? { quality: choice.quality } : {}),
    },
  })
}

export async function loadProgress(itemId: string): Promise<Progress | null> {
  if (isDemo(itemId)) return demoProgress(itemId)
  try {
    return await request<Progress>(`/api/v1/items/${encodeURIComponent(itemId)}/progress`)
  } catch (err) {
    if (err && typeof err === 'object' && 'status' in err && err.status === 404) return null
    throw err
  }
}

/** Marks an item watched, or clears that and its progress when it already was. */
export function setWatched(itemId: string, watched: boolean, durationMs: number): Promise<unknown> {
  if (isDemo(itemId)) return Promise.reject(new DemoError(mockMessage(watched ? 'Mark watched' : 'Mark unwatched')))
  const path = `/api/v1/items/${encodeURIComponent(itemId)}/progress`
  return watched
    ? request(path, { method: 'PUT', body: { position_ms: durationMs, duration_ms: durationMs, watched: true } })
    : request(path, { method: 'DELETE' })
}

/** Saves where the viewer is in an item; past nine tenths it counts as watched. */
export function saveProgress(itemId: string, positionMs: number, durationMs: number): Promise<unknown> {
  if (isDemo(itemId)) return Promise.resolve()
  return request(`/api/v1/items/${encodeURIComponent(itemId)}/progress`, {
    method: 'PUT', body: { position_ms: positionMs, duration_ms: durationMs, watched: positionMs > durationMs * 0.9 },
  })
}
