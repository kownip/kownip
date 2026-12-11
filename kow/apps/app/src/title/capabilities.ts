import Hls from 'hls.js'
import { playbackEngine } from '../player/engine'

/** Codecs worth asking the browser about, by the name moss uses, with an RFC 6381 string for a typical stream.
    H.264 and AAC are not here: every browser that plays HLS has them, so the profile always lists them. */
const VIDEO = {
  hevc: 'hvc1.1.6.L93.B0',
  av1: 'av01.0.05M.08',
  vp9: 'vp09.00.10.08',
}
const AUDIO = {
  ac3: 'ac-3',
  eac3: 'ec-3',
  opus: 'opus',
  flac: 'flac',
  mp3: 'mp4a.6B',
}

/** Whether the browser plays HLS with this codec. Safari answers for its native player; others have none, and say no. */
export type Probe = (codec: string) => boolean

/** Asks a `<video>` element, which is what plays the stream. */
export function nativeProbe(): Probe {
  if (typeof document === 'undefined') return () => false
  const el = document.createElement('video')
  return (codec) => el.canPlayType(`application/vnd.apple.mpegurl; codecs="${codec}"`) !== ''
}

/** Probe the transport actually used by the player, rather than native HLS on Chromium. */
export function playbackProbe(): Probe {
  if (playbackEngine() === 'native') return nativeProbe()
  const source = Hls.getMediaSource()
  return (codec) => {
    const type = /^(hvc1|av01|vp09)/.test(codec) ? 'video' : 'audio'
    return source?.isTypeSupported(`${type}/mp4; codecs="${codec}"`) ?? false
  }
}

/** The codecs this browser decodes, to send with a playback request so moss only transcodes what it has to. */
export function codecsFor(probe: Probe): { video: string[]; audio: string[] } {
  const pick = (table: Record<string, string>) => Object.entries(table).filter(([, codec]) => probe(codec)).map(([name]) => name)
  return { video: ['h264', ...pick(VIDEO)], audio: ['aac', ...pick(AUDIO)] }
}
