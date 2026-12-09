import { useEffect, type RefObject } from 'react'
import { GRID, scrimAt, type Picture } from './scrim'

const PERIOD_MS = 250
const LOST_MS = 1000 // no frame callback for this long while the video moves on: the request is lost
const SCRIM = '--pl-scrim'
const STEP = 0.01 // a smaller change of the scrim is not written
// Safari can spend hundreds of milliseconds reading back a 4K video frame even into a tiny canvas.
// Keep the CSS scrim instead of blocking player controls on high-resolution video.
const MAX_PIXELS = 1920 * 1080

/** Sets `--pl-scrim` on each glass button from the picture right behind it, while the controls show (`on`): a bright or
    loud picture gets a darker pane under the glass, a dark one keeps the floor. A picture the page may not read (a
    cross-origin stream) leaves the CSS default in place.
    The picture is read when it changes: a few times a second while it plays, once after a pause, a seek or a load, never
    in a hidden tab. The places of the buttons are read apart from it, when something can have moved them. */
export function useScrim(video: RefObject<HTMLVideoElement | null>, root: RefObject<HTMLDivElement | null>, on: boolean) {
  useEffect(() => {
    const v = video.current, host = root.current
    if (!on || !v || !host) return
    const canvas = document.createElement('canvas')
    canvas.width = GRID.w; canvas.height = GRID.h
    const ctx = canvas.getContext('2d', { willReadFrequently: true })
    if (!ctx) return

    let hasFrames = 'requestVideoFrameCallback' in HTMLVideoElement.prototype
    let picture: Picture | undefined
    let buttons: HTMLElement[] = []
    let places: { box: DOMRect; at: [HTMLElement, DOMRect][] } | undefined
    const paint = () => {
      if (!picture || !places) return
      for (const [el, rect] of places.at) {
        const next = scrimAt(picture, places.box, rect)
        const written = el.style.getPropertyValue(SCRIM)
        if (!written || Math.abs(next - Number(written)) > STEP) el.style.setProperty(SCRIM, String(next))
      }
    }

    // A ResizeObserver reports each element it starts to observe once, after the next layout. So every read of the places
    // goes through it, also when nothing changed its size, and none forces a layout.
    const layout = new ResizeObserver(() => {
      places = { box: v.getBoundingClientRect(), at: buttons.map((el) => [el, el.getBoundingClientRect()]) }
      paint()
    })
    const find = () => [...host.querySelectorAll<HTMLElement>('.pl-btn')]
    const locate = () => {
      layout.disconnect()
      buttons = find()
      for (const el of [host, v, ...buttons]) layout.observe(el)
    }
    const added = new MutationObserver(() => {
      const now = find()
      if (now.length !== buttons.length || now.some((el, i) => el !== buttons[i])) locate()
    })
    // The player's state and `--pl-ui` are attributes of the root. They move buttons without a transition under reduced motion.
    const restyled = new MutationObserver(locate)
    // A button read in the middle of a transition is in the wrong place: read it again at the end.
    const onMoved = (e: Event) => {
      const property = (e as TransitionEvent).propertyName ?? 'transform' // a keyframe animation moves by `transform`
      const own = e.target === host || buttons.includes(e.target as HTMLElement)
      if ((own ? /^(transform|scale)$/ : /^(width|margin)/).test(property)) locate()
    }

    let last = 0
    let timer = 0
    let frame: number | undefined
    let readable = false
    const measure = () => {
      last = performance.now()
      readable = v.readyState >= 2 && v.videoWidth > 0
      if (!readable) return
      picture = undefined
      const w = v.videoWidth, h = v.videoHeight
      if (w * h > MAX_PIXELS) { for (const el of buttons) el.style.removeProperty(SCRIM); return }
      try { ctx.drawImage(v, 0, 0, GRID.w, GRID.h); picture = { px: ctx.getImageData(0, 0, GRID.w, GRID.h).data, w, h } } catch { return }
      paint()
    }
    const stop = () => {
      window.clearTimeout(timer)
      if (frame !== undefined) v.cancelVideoFrameCallback(frame)
      frame = undefined
    }
    const measureNow = () => {
      stop()
      measure()
      if (hasFrames) frame = v.requestVideoFrameCallback(measureSoon)
      if (!v.paused) checkLater(v.currentTime)
    }
    // Reads a picture that moved on without a frame callback: the browser has none, or it lost the request. Safari loses some
    // after a pause or a seek, and can then lose all that follow, so this goes on without them until the controls show again.
    const checkLater = (at: number) => {
      timer = window.setTimeout(() => {
        if (v.currentTime === at) return checkLater(at)
        hasFrames = false
        measureNow()
      }, hasFrames ? LOST_MS : PERIOD_MS)
    }
    // The picture changed. While paused the read waits a whole period: Safari can fire `seeked` before the new frame is there
    // to read. A seek can also cost Safari the frame request, so this ends the old one, and the read makes a new one.
    const measureSoon = () => {
      stop()
      timer = window.setTimeout(measureNow, v.paused ? PERIOD_MS : Math.max(0, last + PERIOD_MS - performance.now()))
    }
    const onVisible = () => { if (document.hidden) stop(); else measureNow() }
    const onPicture = () => { if (!document.hidden) measureSoon() }
    const onReadable = () => { if (!readable) onPicture() }

    const off = new AbortController()
    const { signal } = off
    for (const type of ['play', 'pause', 'seeked', 'loadeddata', 'resize']) v.addEventListener(type, onPicture, { signal })
    v.addEventListener('canplay', onReadable, { signal })
    document.addEventListener('visibilitychange', onVisible, { signal })
    for (const type of ['transitionend', 'transitioncancel', 'animationend', 'animationcancel']) host.addEventListener(type, onMoved, { signal })
    added.observe(host, { childList: true, subtree: true })
    restyled.observe(host, { attributes: true })
    locate()
    onVisible()
    return () => {
      off.abort()
      stop()
      layout.disconnect()
      added.disconnect()
      restyled.disconnect()
    }
  }, [video, root, on])
}
