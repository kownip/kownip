import type { components } from '@kow/shared'

type Track = components['schemas']['Track']
type VideoFile = components['schemas']['VideoFile']

const VIDEO: Record<string, string> = { h264: 'H.264', hevc: 'HEVC', h265: 'HEVC', av1: 'AV1', vp9: 'VP9', mpeg2video: 'MPEG-2' }
const AUDIO: Record<string, string> = { ac3: 'AC-3', eac3: 'E-AC-3', aac: 'AAC', dts: 'DTS', truehd: 'TrueHD', flac: 'FLAC', opus: 'Opus', mp3: 'MP3' }
const LAYOUT: Record<number, string> = { 1: '1.0', 2: '2.0', 6: '5.1', 7: '6.1', 8: '7.1' }

function resolution(t: Track): string | undefined {
  if (!t.height) return undefined
  if ((t.width ?? 0) >= 3400 || t.height >= 2160) return '4K'
  return `${t.height}p`
}

/** The playback line of a file: resolution, video codec, then the default audio track, e.g.
    "1080p · H.264 · AC-3 5.1". Only what moss reports, and only what matters for playback. */
export function specLine(file: VideoFile | undefined): string {
  if (!file) return ''
  const video = file.tracks.find((t) => t.type === 'video')
  const tracks = file.tracks.filter((t) => t.type === 'audio')
  const audio = tracks.find((t) => t.default) ?? tracks[0]
  const parts = [
    video && resolution(video),
    video?.codec && (VIDEO[video.codec] ?? video.codec.toUpperCase()),
    audio?.codec && [AUDIO[audio.codec] ?? audio.codec.toUpperCase(), audio.channels && (LAYOUT[audio.channels] ?? `${audio.channels}ch`)].filter(Boolean).join(' '),
  ]
  return parts.filter(Boolean).join(' · ')
}

export interface SubtitleChoice {
  number: number
  /** Short code for the button, "EN". */
  code: string
  /** Full label for the menu, "English (SDH)". */
  label: string
}

const names = typeof Intl !== 'undefined' && 'DisplayNames' in Intl ? new Intl.DisplayNames(['en'], { type: 'language' }) : undefined

/** The file's subtitle tracks as menu choices. */
export function subtitleChoices(file: VideoFile | undefined): SubtitleChoice[] {
  return (file?.tracks ?? []).filter((t) => t.type === 'subtitle').map((t) => {
    const lang = t.language ? (names?.of(t.language) ?? t.language) : 'Unknown'
    return {
      number: t.number,
      code: (t.language ?? '?').slice(0, 2).toUpperCase(),
      label: [lang, t.title && t.title !== lang ? t.title : undefined, t.forced ? 'forced' : undefined].filter(Boolean).join(' · '),
    }
  })
}

export interface AudioChoice {
  /** Language code the playback request prefers, "en". */
  language: string
  /** Menu label, "English · E-AC-3 5.1". */
  label: string
  /** The button's value, "English E-AC-3 5.1". */
  short: string
}

/** The file's audio tracks as menu choices. Tracks without a language cannot be asked for, so they are left out. */
export function audioChoices(file: VideoFile | undefined): AudioChoice[] {
  return (file?.tracks ?? []).filter((t) => t.type === 'audio' && t.language).map((t) => {
    const lang = names?.of(t.language!) ?? t.language!
    const format = [t.codec && (AUDIO[t.codec] ?? t.codec.toUpperCase()), t.channels && (LAYOUT[t.channels] ?? `${t.channels}ch`)].filter(Boolean).join(' ')
    return { language: t.language!, label: [lang, format, t.title && t.title !== lang ? t.title : undefined].filter(Boolean).join(' · '), short: [lang, format].filter(Boolean).join(' ') }
  })
}

/** "4K · HEVC · MKV": what a file is, for the video selector. */
export function videoLabel(file: VideoFile | undefined): string {
  if (!file) return '—'
  const video = file.tracks.find((t) => t.type === 'video')
  return [video && resolution(video), video?.codec && (VIDEO[video.codec] ?? video.codec.toUpperCase()), file.container?.toUpperCase()].filter(Boolean).join(' · ') || 'File'
}
