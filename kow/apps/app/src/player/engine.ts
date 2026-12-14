import Hls from 'hls.js'
import type { PlaybackFailure } from './mediaError'
import { registerTimelineOffset, trackHlsOffset } from './timelineOffset'

export type PlaybackEngine = 'hlsjs' | 'native'

/** Safari and iOS keep native HLS; other browsers use HLS.js when MSE is supported. */
export function playbackEngine(userAgent = typeof navigator === 'undefined' ? '' : navigator.userAgent): PlaybackEngine {
  const safari = /iPad|iPhone|iPod/.test(userAgent)
    || (/Safari\//.test(userAgent) && !/Chrome\/|Chromium\/|Edg\/|OPR\/|Android/.test(userAgent))
  return !safari && Hls.isSupported() ? 'hlsjs' : 'native'
}

/**
 * Safari's native HLS drops PQ and HLG variants on a display that can't show HDR, so a master with only those
 * has nothing to play there. HLS.js (ManagedMediaSource) tone-maps them instead.
 */
export function hdrOnly(master: string): boolean {
  const ranges = [...master.matchAll(/^#EXT-X-STREAM-INF:(.*)$/gm)]
    .map(([, attrs]) => /(?:^|,)VIDEO-RANGE=([A-Z]+)/.exec(attrs!)?.[1] ?? 'SDR')
  return ranges.length > 0 && ranges.every((range) => range !== 'SDR')
}

/** Native HLS on a display without HDR, where HLS.js could take an HDR-only stream instead. */
function sdrDisplayWithFallback(): boolean {
  return Hls.isSupported() && typeof matchMedia === 'function' && !matchMedia('(dynamic-range: high)').matches
}

/** Own the transport for one source; disposing also aborts its requests/workers. */
export function attachPlayback(video: HTMLVideoElement, src: string, onFailure: (failure: PlaybackFailure) => void): () => void {
  let player: Hls | undefined
  const abort = new AbortController()
  const start = (engine: PlaybackEngine) => {
    if (abort.signal.aborted) return
    if (engine === 'native') {
      video.src = src
      return
    }
    player = new Hls({
      // Kow loads the selected subtitle document and draws it with Preferences.
      enableWebVTT: false,
      enableIMSC1: false,
      enableCEA708Captions: false,
    })
    player.on(Hls.Events.ERROR, (_event, data) => {
      if (!data.fatal) return // HLS.js handles retryable failures itself.
      const message = data.type === Hls.ErrorTypes.NETWORK_ERROR
        ? 'The video could not be loaded because of a network problem. Check your connection and try again.'
        : data.type === Hls.ErrorTypes.MEDIA_ERROR
          ? 'The browser could not decode the video or audio stream. Try a lower video quality.'
          : 'The player could not load this stream. Try again or choose a lower video quality.'
      // Avoid exposing signed stream URLs from loader errors.
      onFailure({ message, details: `HLS.js: ${data.type} (${data.details})` })
      player?.stopLoad()
    })
    registerTimelineOffset(video, trackHlsOffset(player, Hls.Events))
    player.attachMedia(video)
    player.loadSource(src)
  }
  const engine = playbackEngine()
  if (engine === 'native' && sdrDisplayWithFallback()) {
    // Native stays the choice when the master can't be read; its own load then reports the failure.
    fetch(src, { signal: abort.signal })
      .then((res) => (res.ok ? res.text() : ''))
      .then((master) => start(hdrOnly(master) ? 'hlsjs' : 'native'), () => start('native'))
  } else {
    start(engine)
  }
  return () => {
    abort.abort()
    registerTimelineOffset(video, null)
    player?.destroy()
    video.pause()
    video.removeAttribute('src')
    video.load()
  }
}
