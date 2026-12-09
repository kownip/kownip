import { loadPreference, savePreference } from '../queries/preferences'

/** The viewer's `playback` preference document on moss. moss reads `subtitles.mode` and `subtitles.language` (and
    `audio.language`) when it picks the tracks of a stream, so this is where "Show subtitles" and "Preferred language" live. */

export type SubtitleMode = 'off' | 'foreign_only' | 'always'
/** An ISO 639 code, or `original` for the title's own language. */
export type SubtitleLanguage = string

type Doc = { version: number; audio?: { language?: string; [key: string]: unknown }; subtitles?: { mode?: SubtitleMode; language?: SubtitleLanguage }; [key: string]: unknown }

const KEY = 'playback'

/** The stored document; none stored (404) is an empty one. */
export async function loadPlaybackDoc(): Promise<Doc> {
  return (await loadPreference<Doc>(KEY)) ?? { version: 1 }
}

/** Merge a change into the subtitles part of the document and keep everything else that is in it (audio, autoplay, and
    whatever a newer client wrote). Returns the document as saved. */
export function withSubtitles(doc: Doc, change: { mode?: SubtitleMode; language?: SubtitleLanguage }): Doc {
  return { ...doc, version: Math.max(doc.version || 1, 1), subtitles: { ...doc.subtitles, ...change } }
}

export async function saveSubtitles(change: { mode?: SubtitleMode; language?: SubtitleLanguage }): Promise<Doc> {
  const next = withSubtitles(await loadPlaybackDoc(), change)
  await savePreference(KEY, next)
  return next
}

/** Save an audio language without losing the other playback preferences. */
export async function saveAudioLanguage(language: string): Promise<Doc> {
  const doc = await loadPlaybackDoc()
  const next = { ...doc, version: Math.max(doc.version || 1, 1), audio: { ...doc.audio, language } }
  await savePreference(KEY, next)
  return next
}
