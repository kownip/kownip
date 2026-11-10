import { mockMessage, request, type components } from '@kow/shared'
import { codecsFor, playbackProbe } from './capabilities'
import { DemoError, demoProgress, isDemo } from './demo'

type Progress = components['schemas']['Progress']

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
      ...(choice.audio ? { preferences: { audio_languages: [choice.audio] } } : {}),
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
