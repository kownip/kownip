import { request } from '@kow/shared'

/** The viewer's `playback` preference document on moss. moss reads `subtitles.mode` and `subtitles.language` (and
    `audio.language`) when it picks the tracks of a stream, so this is where "Show subtitles" and "Preferred language" live. */

export type SubtitleMode = 'off' | 'foreign_only' | 'always'
/** An ISO 639 code, or `original` for the title's own language. */
export type SubtitleLanguage = string

type Doc = { version: number; audio?: { language?: string; [key: string]: unknown }; subtitles?: { mode?: SubtitleMode; language?: SubtitleLanguage }; [key: string]: unknown }

const PATH = '/api/v1/me/preferences/playback'

/** The stored document; none stored (404) is an empty one. */
export async function loadPlaybackDoc(): Promise<Doc> {
  try {
    return (await request<{ value: Doc }>(PATH)).value
  } catch (err) {
    if (err && typeof err === 'object' && 'status' in err && err.status === 404) return { version: 1 }
    throw err
  }
}

/** Merge a change into the subtitles part of the document and keep everything else that is in it (audio, autoplay, and
    whatever a newer client wrote). Returns the document as saved. */
export function withSubtitles(doc: Doc, change: { mode?: SubtitleMode; language?: SubtitleLanguage }): Doc {
  return { ...doc, version: Math.max(doc.version || 1, 1), subtitles: { ...doc.subtitles, ...change } }
}

export async function saveSubtitles(change: { mode?: SubtitleMode; language?: SubtitleLanguage }): Promise<Doc> {
  const next = withSubtitles(await loadPlaybackDoc(), change)
  await request(PATH, { method: 'PUT', body: { value: next } })
  return next
}


/** Save an audio language without losing the other playback preferences. */
export async function saveAudioLanguage(language: string): Promise<Doc> {
  const doc = await loadPlaybackDoc()
  const next = { ...doc, version: Math.max(doc.version || 1, 1), audio: { ...doc.audio, language } }
  await request(PATH, { method: 'PUT', body: { value: next } })
  return next
}
