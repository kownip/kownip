import { getConfig, mockMessage, request, type components } from '@kow/shared'
import { randomId } from '../lounge/api'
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

/** Saves the original file of a movie or an episode to the device. moss gives a signed link (relative to the server);
    the link answers with `Content-Disposition: attachment`, so a click on an anchor saves the file and the page stays. */
export async function downloadFile(itemId: string, fileId: string): Promise<void> {
  if (isDemo(itemId)) throw new DemoError(mockMessage('Download'))
  const res = await request<components['schemas']['FileDownload']>(`/api/v1/files/${encodeURIComponent(fileId)}/download`, { method: 'POST' })
  const link = document.createElement('a')
  link.href = `${getConfig().apiBase}${res.url}`
  link.download = res.file_name
  link.rel = 'noopener'
  document.body.append(link)
  link.click()
  link.remove()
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

/** Puts this page's saves in order: they can reach moss out of order, and moss keeps the one with the highest `seq`. */
const player = { id: randomId(), seq: 0 }
const nextSave = () => ({ id: player.id, seq: ++player.seq })

/** Marks an item watched, or clears that and its progress when it already was. */
export function setWatched(itemId: string, watched: boolean, durationMs: number): Promise<unknown> {
  if (isDemo(itemId)) return Promise.reject(new DemoError(mockMessage(watched ? 'Mark watched' : 'Mark unwatched')))
  const path = `/api/v1/items/${encodeURIComponent(itemId)}/progress`
  return watched
    ? request(path, { method: 'PUT', body: { position_ms: durationMs, duration_ms: durationMs, watched: true, player: nextSave() } })
    : request(path, { method: 'DELETE' })
}

/** Saves where the viewer is in an item, also when the page closes; past nine tenths it counts as watched. */
export function saveProgress(itemId: string, positionMs: number, durationMs: number): Promise<unknown> {
  if (isDemo(itemId)) return Promise.resolve()
  return request(`/api/v1/items/${encodeURIComponent(itemId)}/progress`, {
    method: 'PUT', keepalive: true,
    body: { position_ms: positionMs, duration_ms: durationMs, watched: positionMs > durationMs * 0.9, player: nextSave() },
  })
}

/** Per-item track choices. Subtitle track numbers are tied to the selected file. */
export interface SavedSubtitle { pick: SubtitlePick; fileId?: string }
type ItemChoices = { version: number; pick?: SubtitlePick; fileId?: string; audioLanguage?: string; [key: string]: unknown }
const subtitleKey = (itemId: string) => `item-subtitle-${itemId}`
const subtitleWrites = new Map<string, Promise<unknown>>()
async function readItemChoices(itemId: string): Promise<ItemChoices | undefined> {
  if (isDemo(itemId)) return undefined
  try {
    await subtitleWrites.get(itemId)?.catch(() => {})
    const res = await request<{ value: ItemChoices }>(`/api/v1/me/preferences/${encodeURIComponent(subtitleKey(itemId))}`)
    return res.value?.version === 1 ? res.value : undefined
  } catch { return undefined }
}
/** The saved subtitle choice, or `null` when there is none: react-query does not accept `undefined` as data. */
export async function loadSubtitle(itemId: string): Promise<SavedSubtitle | null> {
  const doc = await readItemChoices(itemId)
  const { pick, fileId } = doc ?? {}
  if (!pick || typeof pick !== 'object') return null
  if ('off' in pick && pick.off === true) return { pick }
  if ('track' in pick && Number.isInteger(pick.track) && pick.track > 0 && typeof fileId === 'string') return { pick, fileId }
  if ('burn' in pick && Number.isInteger(pick.burn) && pick.burn > 0 && typeof fileId === 'string') return { pick, fileId }
  return null
}
/** The saved audio language, or `null` when there is none. */
export async function loadItemAudio(itemId: string): Promise<string | null> {
  const doc = await readItemChoices(itemId)
  return typeof doc?.audioLanguage === 'string' && doc.audioLanguage.trim() ? doc.audioLanguage : null
}
function updateItemChoices(itemId: string, change: Partial<ItemChoices>): Promise<unknown> {
  if (isDemo(itemId)) return Promise.resolve()
  const previous = subtitleWrites.get(itemId) ?? Promise.resolve()
  const next = previous.catch(() => {}).then(async () => {
    // Read directly: readItemChoices waits for the write queue, which includes this write.
    let doc: ItemChoices = { version: 1 }
    try { doc = (await request<{ value: ItemChoices }>(`/api/v1/me/preferences/${encodeURIComponent(subtitleKey(itemId))}`)).value }
    catch (err) { if (!err || typeof err !== 'object' || !('status' in err) || err.status !== 404) throw err }
    return request(`/api/v1/me/preferences/${encodeURIComponent(subtitleKey(itemId))}`, { method: 'PUT', body: { value: { ...doc, ...change, version: 1 } } })
  })
  subtitleWrites.set(itemId, next)
  void next.finally(() => { if (subtitleWrites.get(itemId) === next) subtitleWrites.delete(itemId) }).catch(() => {})
  return next
}
export function saveSubtitle(itemId: string, pick: SubtitlePick, fileId?: string): Promise<unknown> {
  return updateItemChoices(itemId, { pick, fileId })
}
export function clearItemSubtitle(itemId: string): Promise<unknown> {
  return updateItemChoices(itemId, { pick: undefined, fileId: undefined })
}
export function clearItemAudio(itemId: string): Promise<unknown> {
  return updateItemChoices(itemId, { audioLanguage: undefined })
}
export function saveItemAudio(itemId: string, audioLanguage: string): Promise<unknown> {
  return updateItemChoices(itemId, { audioLanguage })
}
