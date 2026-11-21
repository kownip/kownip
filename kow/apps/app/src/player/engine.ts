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

/** Own the transport for one source; disposing also aborts its requests/workers. */
export function attachPlayback(video: HTMLVideoElement, src: string, hls: boolean, onFailure: (failure: PlaybackFailure) => void): () => void {
  let player: Hls | undefined
  if (hls && playbackEngine() === 'hlsjs') {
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
  } else {
    video.src = src
  }
  return () => {
    registerTimelineOffset(video, null)
    player?.destroy()
    video.pause()
    video.removeAttribute('src')
    video.load()
  }
}
