import { useEffect, useEffectEvent, type RefObject } from 'react'
import { PgsRenderer } from 'libpgs'
// Vite does not find the worker inside the package, so it is handed over by name.
import workerUrl from 'libpgs/dist/libpgs.worker.js?url'

interface PgsLayerProps {
  video: RefObject<HTMLVideoElement | null>
  /** The whole raw `.sup` document of the track, absolute. */
  url: string
  /** The document did not load, or libpgs could not read it. */
  onFail: () => void
}

/** A PGS track drawn in the browser: libpgs reads the `.sup` document that moss serves beside the stream and paints each
    picture on a canvas over the video. The canvas goes directly after the video, so the controls stay over it, and each
    renderer gets a new canvas: a worker takes the canvas over as an OffscreenCanvas, and a canvas is taken over only once.
    The whole document is fetched first: the stream reader of libpgs failed in the subtitle spike
    (`spikes/subtitles/VERDICT.md`). The `.sup` times are on the clock of the file, as are `video.currentTime` and the
    ASS cues. */
export default function PgsLayer({ video, url, onFail }: PgsLayerProps) {
  const fail = useEffectEvent(onFail)
  useEffect(() => {
    const el = video.current
    if (!el) return
    const abort = new AbortController()
    let renderer: PgsRenderer | undefined
    let board: HTMLCanvasElement | undefined
    let stop = () => {}
    // libpgs draws again only when the picture to show changes, so a check on each frame costs little. It also listens
    // to `timeupdate`, which comes about four times a second: on its own, a picture could show a quarter second late.
    const tick = () => {
      renderer?.renderAtTimestamp(el.currentTime)
      if ('requestVideoFrameCallback' in el) {
        const id = el.requestVideoFrameCallback(tick)
        stop = () => el.cancelVideoFrameCallback(id)
      } else {
        const id = requestAnimationFrame(tick)
        stop = () => cancelAnimationFrame(id)
      }
    }
    void (async () => {
      try {
        const res = await fetch(url, { signal: abort.signal })
        if (!res.ok) throw new Error(`HTTP ${res.status}`)
        const buffer = await res.arrayBuffer()
        if (abort.signal.aborted) return
        board = document.createElement('canvas')
        board.className = 'pl-pgs'
        board.setAttribute('aria-hidden', 'true')
        el.after(board)
        renderer = new PgsRenderer({ video: el, canvas: board, workerUrl, aspectRatio: 'contain' })
        await renderer.loadFromBuffer(buffer)
        if (abort.signal.aborted) return
        tick()
      } catch {
        if (!abort.signal.aborted) fail()
      }
    })()
    return () => {
      abort.abort()
      stop()
      renderer?.dispose()
      board?.remove()
    }
  }, [video, url])
  return null
}
