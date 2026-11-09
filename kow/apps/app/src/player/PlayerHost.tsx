import { useCallback, useEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode, type RefObject } from 'react'
import { matchPath, useLocation, useNavigate } from 'react-router'
import { BackIcon, CastIcon, FullscreenIcon, MiniPlayerIcon, MutedIcon, OpenPlayerIcon, PauseIcon, PlayIcon, ResizeIcon, SkipBackIcon, SkipForwardIcon, CloseIcon, SubtitlesIcon, VolumeIcon, ApiError, getConfig } from '@kow/shared'
import { isDemo } from '../title/demo'
import { requestPlayback, saveProgress } from '../title/playback'
import { PlayContext, PlayLoadingContext, type PlayFn } from './context'
import { clampBox, heightOf, sizeIndex, sizes, type Box } from './mini'
import { luminance, scrimFor } from './scrim'
import { fraction, nextSpeed, seekTo, stamp } from './time'
import './PlayerHost.css'

const IDLE_MS = 3000
const SKIP = 10
const SAVE_MS = 10_000
/** The loading screen on every way into the player page, however ready the stream already is: the ring turns for one whole
    turn (`--dur-loop`), then closes into a circle (`--dur-base`) and the play button takes its place. */
const TURN_MS = 1100
const CLOSE_MS = 220
const FADE_MS = 220 // the picture's fade-in (`--dur-base`), before it starts playing
const HOLD_MS = 300 // how long the play button stays over the picture once it is playing, before it bounces out
const POP_MS = 380 // the bounce out (`--dur-slow`)
const TALLY_MS = 900 // taps closer together than this add up in the skipped total
const TALLY_FADE_MS = 220 // the total's fade-out (`--dur-base`)
const LATE_MS = 700 // how long a shortcut's animations wait for the controls to come up (`--dur-base`), plus their own time

/** What is playing. The id is moss's item id; the rest is what the page says about it. */
interface Session { id: string; title: string; sub: string; start: number }

/** A round glass button: its own pane floating over the picture, never inside another glass. */
/** Keys that answer with an animation on the controls. */
const SHORTCUTS: Record<string, true> = { ' ': true, k: true, j: true, l: true, ArrowLeft: true, ArrowRight: true, m: true, f: true }

function Btn({ label, onClick, className = '', ping, children }: { label: string; onClick: () => void; className?: string; ping?: number; children: ReactNode }) {
  return (
    <button type="button" className={`kow-glass kow-glass--control pl-btn ${className}`} data-material="control" aria-label={label} title={label} onClick={onClick}>
      {/* Every use of the button (a click or its shortcut) replays a press: `ping` counts them. */}
      {ping === undefined ? children : <span key={ping} className="pl-ping" data-on={ping ? '' : undefined}>{children}</span>}
    </button>
  )
}

/** Sets `--pl-scrim` on each glass button from the picture right behind it, a few times a second while the controls
    show: a bright or loud picture gets a darker pane under the glass, a dark one keeps the floor. A picture the page
    may not read (a cross-origin stream) leaves the CSS default in place. */
function useScrim(video: RefObject<HTMLVideoElement | null>, root: RefObject<HTMLDivElement | null>, on: boolean) {
  useEffect(() => {
    if (!on) return
    const W = 64, H = 36
    const canvas = document.createElement('canvas')
    canvas.width = W; canvas.height = H
    const ctx = canvas.getContext('2d', { willReadFrequently: true })
    if (!ctx) return
    const measure = () => {
      const v = video.current, host = root.current
      if (!v || !host || v.readyState < 2 || !v.videoWidth) return
      try { ctx.drawImage(v, 0, 0, W, H) } catch { return }
      let px: Uint8ClampedArray
      try { px = ctx.getImageData(0, 0, W, H).data } catch { return }
      // The picture sits letterboxed inside the element (object-fit: contain); find where.
      const box = v.getBoundingClientRect()
      const k = Math.min(box.width / v.videoWidth, box.height / v.videoHeight)
      const pw = v.videoWidth * k, ph = v.videoHeight * k
      const pl = box.left + (box.width - pw) / 2, pt = box.top + (box.height - ph) / 2
      host.querySelectorAll<HTMLElement>('.pl-btn').forEach((el) => {
        const r = el.getBoundingClientRect()
        const x0 = Math.max(0, Math.floor(((r.left - pl) / pw) * W)), x1 = Math.min(W, Math.ceil(((r.right - pl) / pw) * W))
        const y0 = Math.max(0, Math.floor(((r.top - pt) / ph) * H)), y1 = Math.min(H, Math.ceil(((r.bottom - pt) / ph) * H))
        let sum = 0, n = 0
        for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) { const i = (y * W + x) * 4; sum += luminance(px[i]!, px[i + 1]!, px[i + 2]!); n++ }
        // Off the picture (the black bars) is dark: leave the floor.
        el.style.setProperty('--pl-scrim', String(scrimFor(n ? sum / n : 0)))
      })
    }
    measure()
    const t = window.setInterval(measure, 250)
    return () => window.clearInterval(t)
  }, [video, root, on])
}

/** Keeps the controls the same physical size when the browser zoom changes: `--pl-ui` is the pixel density the page
    opened with over the density now, and the controls' CSS `zoom` cancels the difference. A page that was already
    zoomed on arrival counts as its own 100%, since the browser does not say what zoom is. */
function useZoomCompensation(root: RefObject<HTMLDivElement | null>) {
  useEffect(() => {
    const base = window.devicePixelRatio
    const set = () => root.current?.style.setProperty('--pl-ui', String(base / window.devicePixelRatio))
    set()
    window.addEventListener('resize', set)
    return () => window.removeEventListener('resize', set)
  }, [root])
}

/** Whether the browser knows a screen to send this video to, and the call that opens its picker: the Remote Playback API
    (Chrome, Edge) or AirPlay (Safari). Nothing is shown until a screen is found. */
function useCast(video: RefObject<HTMLVideoElement | null>) {
  const [can, setCan] = useState(false)
  useEffect(() => {
    const el = video.current
    if (!el) return
    const apple = 'webkitShowPlaybackTargetPicker' in el
    const onApple = (e: Event) => setCan((e as Event & { availability?: string }).availability === 'available')
    if (apple) el.addEventListener('webkitplaybacktargetavailabilitychanged', onApple)
    let id: number | undefined
    el.remote?.watchAvailability(setCan).then((n) => { id = n }).catch(() => {})
    return () => {
      if (apple) el.removeEventListener('webkitplaybacktargetavailabilitychanged', onApple)
      if (id !== undefined) void el.remote?.cancelWatchAvailability(id).catch(() => {})
    }
  }, [video])
  const open = () => {
    const el = video.current as (HTMLVideoElement & { webkitShowPlaybackTargetPicker?: () => void }) | null
    if (!el) return
    if (el.webkitShowPlaybackTargetPicker) el.webkitShowPlaybackTargetPicker()
    else void el.remote?.prompt().catch(() => {})
  }
  return { can, open }
}

/** Where the corner card sits and how big it is; remembered for the rest of the visit. `null` is the default corner. */
let remembered: Box | null = null

/** Dragging the card by its picture, and stepping it through its three sizes. A drag past a few pixels is not a click, so the
    picture's click (open the player page) checks `moved` first. */
function useMiniBox(root: RefObject<HTMLDivElement | null>, on: boolean) {
  const [box, setBoxState] = useState<Box | null>(remembered)
  const moved = useRef(false)
  const setBox = (b: Box | null) => { remembered = b; setBoxState(b) }

  // The window shrinking can leave the card off screen or too big.
  useEffect(() => {
    if (!on) return
    const fit = () => setBoxState((b) => (b ? (remembered = clampBox(b, innerWidth, innerHeight)) : b))
    window.addEventListener('resize', fit)
    return () => window.removeEventListener('resize', fit)
  }, [on])

  const start = (e: ReactPointerEvent) => {
    if (e.button !== 0 || !root.current) return
    if ((e.target as HTMLElement).closest('button')) return
    const r = root.current.getBoundingClientRect()
    const from: Box = { x: r.left, y: r.top, w: r.width }
    const x0 = e.clientX, y0 = e.clientY
    moved.current = false
    const onMove = (m: PointerEvent) => {
      const dx = m.clientX - x0, dy = m.clientY - y0
      if (!moved.current && Math.hypot(dx, dy) < 4) return
      moved.current = true
      setBox(clampBox({ ...from, x: from.x + dx, y: from.y + dy }, innerWidth, innerHeight))
    }
    const onUp = () => {
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
      // The click that follows the release is the drag's own; let it go by before clicks count again.
      window.setTimeout(() => { moved.current = false }, 0)
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
  }
  const size = sizeIndex(box?.w ?? sizes(innerWidth, innerHeight)[1], innerWidth, innerHeight)
  /** Small, medium, large, then back to small. The bottom-right corner stays where it is, so the card grows up and left. */
  const cycle = () => {
    const r = root.current?.getBoundingClientRect()
    if (!r) return
    const w = sizes(innerWidth, innerHeight)[(size + 1) % 3]!
    setBox(clampBox({ w, x: r.right - w, y: r.bottom - heightOf(w) }, innerWidth, innerHeight))
  }
  const style: CSSProperties | undefined = box ? { left: box.x, top: box.y, right: 'auto', bottom: 'auto', width: box.w } : undefined
  return { style, moved, start, size, cycle }
}

interface PlayerProps {
  session: Session
  full: boolean
  /** Shrink to the corner card: leave the player page, the picture keeps playing. */
  onMinimize: () => void
  /** End the stream. */
  onStop: () => void
  /** Told whether this stream is waiting for its first picture. */
  onLoading: (loading: boolean) => void
  /** Open the player page again from the corner. */
  onExpand: (atMs: number) => void
}

/** One stream. Mounted for as long as something is playing, on the player page or in the corner: the video element
    never moves in the tree, so changing mode never reloads it. */
function Player({ session, full, onMinimize, onStop, onExpand, onLoading }: PlayerProps) {
  const video = useRef<HTMLVideoElement>(null)
  const root = useRef<HTMLDivElement>(null)
  const bar = useRef<HTMLDivElement>(null)
  const idle = useRef<number>(0)

  const demo = isDemo(session.id)
  const [fetched, setFetched] = useState<string>()
  const src = demo ? './demo/sample.webm' : fetched
  const [failed, setFailed] = useState<string>()
  const [tries, setTries] = useState(0)
  const [playing, setPlaying] = useState(false)
  const [waiting, setWaiting] = useState(true)
  const [started, setStarted] = useState(false) // the first picture has arrived
  const loading = !started && !failed
  useEffect(() => { onLoading(loading); return () => onLoading(false) }, [loading]) // eslint-disable-line react-hooks/exhaustive-deps -- onLoading only sets state
  // Every way into the player page (a click on Play, or opening it from the corner) starts with the loading screen:
  // droplets of water orbit where the play button will be, and once the stream is ready (and they have had a moment) they
  // pour together into a ring on the button's edge and the glass button rises out of it. The picture waits behind the
  // screen and starts when it is gone.
  const [intro, setIntro] = useState(true)
  const [settled, setSettled] = useState(false) // the droplets have orbited their minimum
  // After the loading screen the page is bare: just the play button over the picture, which fades in and starts, and then
  // the button bounces out. 'in' = the button is up, 'out' = it is bouncing out, 'gone' = for a frame, so the controls'
  // own fade does not show it again; the controls come with the next mouse move.
  const [opening, setOpening] = useState<'in' | 'out' | 'gone' | false>('in')
  const [rolling, setRolling] = useState(false) // the picture is moving (the video's own `playing` event)
  const [wasFull, setWasFull] = useState(full)
  if (full !== wasFull) { setWasFull(full); if (full) { setIntro(true); setSettled(false); setOpening('in'); setRolling(false) } }
  const pouring = intro && started && settled
  const resume = useRef(true) // whether to play when the loading screen ends
  const [time, setTime] = useState(0)
  const [length, setLength] = useState(0)
  const [buffered, setBuffered] = useState(0)
  const [speed, setSpeed] = useState(1)
  const [muted, setMuted] = useState(false)
  const [volume, setVolume] = useState(1) // the video's own volume, kept in step by its volumechange event
  const [up, setUp] = useState(true)
  const [toast, setToast] = useState<string | undefined>(() => (session.start > 1000 ? `Resuming at ${stamp(session.start / 1000)}` : undefined))
  const [scrub, setScrub] = useState<number>()
  // The last skip: which way, how many taps, how many seconds in all (taps in one direction add up), and whether the
  // total is on its way out. The icon replays its hop on every tap; the total shows beside the button.
  const [hop, setHop] = useState<{ dir: -1 | 1; n: number; total: number; done?: boolean }>()
  const tally = useRef(0)
  // The volume readout that the volume keys and M raise, and a press on the button a shortcut stands for.
  const [hud, setHud] = useState<{ n: number; level: number; off: boolean; done?: boolean }>()
  const hudTimer = useRef(0)
  const [late, setLate] = useState(false) // a shortcut brought the hidden controls up: its animation waits for them
  const lateTimer = useRef(0)
  const [pings, setPings] = useState<Record<string, number>>({})
  const ping = (id: string) => setPings((p) => ({ ...p, [id]: (p[id] ?? 0) + 1 }))

  useEffect(() => {
    if (demo) return
    let live = true
    requestPlayback(session.id)
      .then((res) => { if (live) setFetched(`${getConfig().apiBase}${res.url}`) })
      .catch((err) => {
        if (!live) return
        // moss probes a file on demand; say so when that is what went wrong.
        const code = err instanceof ApiError ? err.code : undefined
        setFailed(code === 'probe_failed' ? 'Failed to probe this file. Try again.'
          : code === 'probe_timeout' ? 'Probing this file is taking too long. Try again in a moment.'
          : "The server didn't start the stream. Check that it is reachable.")
      })
    return () => { live = false }
  }, [session.id, tries, demo])

  const save = useCallback(() => {
    const el = video.current
    if (!el || demo || !el.duration || !el.currentTime) return
    void saveProgress(session.id, Math.round(el.currentTime * 1000), Math.round(el.duration * 1000)).catch(() => {})
  }, [session.id, demo])

  // Save while it plays, and drop the stream when this unmounts: a removed <video> can keep fetching until it is collected.
  useEffect(() => {
    if (!playing) return
    const t = window.setInterval(save, SAVE_MS)
    return () => window.clearInterval(t)
  }, [playing, save])
  // The stream is attached and dropped by one effect, so effects that run twice in dev still leave it attached: a removed
  // <video> can keep fetching until it is collected, so this empties it explicitly.
  useEffect(() => {
    const el = video.current
    if (!el || !src) return
    el.src = src
    return () => { el.pause(); el.removeAttribute('src'); el.load() }
  }, [src])

  useEffect(() => {
    if (!intro) return
    const t = window.setTimeout(() => setSettled(true), TURN_MS)
    return () => window.clearTimeout(t)
  }, [intro])
  // The ring's pour ends the screen (onTransitionEnd on the full ring); this is the way out when no transition runs
  // (reduced motion) or one is cut short.
  useEffect(() => {
    if (!pouring) return
    const reduce = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    const t = window.setTimeout(() => setIntro(false), reduce ? 0 : CLOSE_MS + 300)
    return () => window.clearTimeout(t)
  }, [pouring])
  // A stream that was already playing (opened from the corner) is held behind the loading screen...
  useEffect(() => {
    const el = video.current
    if (!el || !intro) return
    if (el.readyState > 0) resume.current = !el.paused
    el.pause()
  }, [intro])
  // ...and once the screen is gone the picture fades in (`--dur-base` on .pl-video) and only then starts.
  useEffect(() => {
    const el = video.current
    if (!el || intro || !started) return
    const reduce = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    const ts: number[] = []
    const later = (fn: () => void, ms: number) => { ts.push(window.setTimeout(fn, reduce ? 0 : ms)) }
    // Paused when it arrived (or the user paused during the fade): there is nothing to fade out, hand over the controls.
    if (!resume.current) later(() => setOpening(false), 0)
    later(() => { if (el.paused && resume.current) void el.play().catch(() => {
      // A browser that won't start the sound unasked still starts the picture, muted; the volume button turns it back on.
      setMuted(true)
      el.muted = true
      void el.play().catch(() => {})
    }) }, FADE_MS)
    return () => ts.forEach((t) => window.clearTimeout(t))
  }, [intro, started])
  // The button bounces out only once the picture is really playing, HOLD_MS after the first frame moves.
  useEffect(() => {
    if (opening === false || intro || !rolling) return
    const reduce = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    const next = opening === 'in' ? 'out' : opening === 'out' ? 'gone' : false
    const ms = opening === 'in' ? HOLD_MS : opening === 'out' ? POP_MS : 100
    const t = window.setTimeout(() => { if (opening === 'in') setUp(false); setOpening(next) }, reduce ? 0 : ms)
    return () => window.clearTimeout(t)
  }, [opening, intro, rolling])

  useEffect(() => {
    if (!toast) return
    const t = window.setTimeout(() => setToast(undefined), 3500)
    return () => window.clearTimeout(t)
  }, [toast])

  const cast = useCast(video)
  const mini = useMiniBox(root, !full)
  // Entering the player page puts focus on the player, so the keys work without a click first.
  useEffect(() => { if (full) root.current?.focus({ preventScroll: true }) }, [full])
  useScrim(video, root, full && (up || !playing))
  useZoomCompensation(root)

  // Mouse, touch and keys bring the controls up, except while the page is opening: its play button has the screen to itself
  // until it is gone, so a mouse that keeps moving cannot bring the controls in, out and in again.
  const wake = () => {
    if (opening) return
    setUp(true)
    window.clearTimeout(idle.current)
    idle.current = window.setTimeout(() => { if (video.current && !video.current.paused) setUp(false) }, IDLE_MS)
  }
  useEffect(() => { idle.current = window.setTimeout(() => setUp(false), IDLE_MS); return () => window.clearTimeout(idle.current) }, [])

  const v = () => video.current!
  // Grace period: while the loading screen and the opening play button are still at it, a click or a space cannot pause
  // the picture that has just started (a click before it starts, when the browser held it back, still starts it).
  const locked = intro || (opening !== false && playing)
  const toggle = () => { if (locked) return; const el = v(); if (el.paused) void el.play(); else el.pause() }
  const skip = (by: number) => {
    v().currentTime = seekTo(v().currentTime, by, v().duration)
    const dir = by < 0 ? -1 : 1
    setHop((h) => ({ dir, n: (h?.n ?? 0) + 1, total: h && !h.done && h.dir === dir ? h.total + Math.abs(by) : Math.abs(by) }))
    window.clearTimeout(tally.current)
    tally.current = window.setTimeout(() => {
      setHop((h) => h && { ...h, done: true })
      tally.current = window.setTimeout(() => setHop(undefined), TALLY_FADE_MS)
    }, TALLY_MS)
  }
  const showHud = (level: number, off: boolean) => {
    setHud((h) => ({ n: (h?.n ?? 0) + 1, level, off }))
    window.clearTimeout(hudTimer.current)
    hudTimer.current = window.setTimeout(() => {
      setHud((h) => h && { ...h, done: true })
      hudTimer.current = window.setTimeout(() => setHud(undefined), TALLY_FADE_MS)
    }, 1200)
  }
  const nudge = (by: number) => { const el = v(); el.volume = Math.min(1, Math.max(0, el.volume + by)); if (by > 0 && muted) setMuted(false); showHud(el.volume, muted && by <= 0) }
  const mute = (fromKey?: boolean) => { const off = !muted; setMuted(off); ping('mute'); if (fromKey) showHud(v().volume, off) }
  const fullscreen = () => {
    ping('full')
    if (document.fullscreenElement) void document.exitFullscreen(); else void root.current?.requestFullscreen() }
  const stop = () => {
    save()
    if (document.fullscreenElement) void document.exitFullscreen()
    onStop()
  }
  const minimize = () => { if (document.fullscreenElement) void document.exitFullscreen(); save(); onMinimize() }

  const key = (e: KeyboardEvent) => {
    if ((e.target as HTMLElement).closest('button') && (e.key === ' ' || e.key === 'Enter')) return
    if ((e.target as HTMLElement).closest('input')) { wake(); return } // the volume slider takes its own keys
    // Controls that are hidden come up first, showing the icon as it is; only then does the shortcut's animation play.
    if (!opening && !(up || !playing) && e.key in SHORTCUTS) {
      setLate(true)
      window.clearTimeout(lateTimer.current)
      lateTimer.current = window.setTimeout(() => setLate(false), LATE_MS)
    }
    const map: Record<string, () => void> = {
      ' ': toggle, k: toggle, j: () => skip(-SKIP), l: () => skip(SKIP), ArrowLeft: () => skip(-5), ArrowRight: () => skip(5),
      ArrowUp: () => nudge(0.1), ArrowDown: () => nudge(-0.1),
      m: () => mute(true), f: fullscreen, Escape: stop, // in browser fullscreen, Esc only leaves fullscreen first
    }
    const act = map[e.key]
    if (act) { e.preventDefault(); act() }
    wake()
  }

  const drag = (e: ReactPointerEvent<HTMLDivElement>) => {
    const r = bar.current!.getBoundingClientRect()
    const f = fraction(e.clientX, r.left, r.width)
    setScrub(f)
    if (e.type === 'pointerup') { v().currentTime = f * length; setScrub(undefined) }
  }

  const shown = scrub !== undefined ? scrub * length : time
  const pct = length ? (shown / length) * 100 : 0
  const css = { '--played': `${pct}%`, '--loaded': `${length ? (buffered / length) * 100 : 0}%` } as CSSProperties

  return (
    // eslint-disable-next-line jsx-a11y/no-static-element-interactions
    <div ref={root} className="pl" data-mode={full ? 'full' : 'mini'} data-up={up || !playing || (opening && opening !== 'gone') || undefined} data-opening={opening || undefined} data-locked={locked || undefined} data-late={late || undefined} data-boot={started && !intro ? undefined : ''} data-pour={pouring ? '' : undefined} data-failed={failed ? '' : undefined}
      style={full ? undefined : mini.style} onPointerDown={full ? undefined : mini.start}
      onPointerMove={full ? wake : undefined} onKeyDown={full ? key : undefined} tabIndex={-1} aria-label="Player">
      {/* Captions come with the stream when moss serves them. */}
      {/* eslint-disable-next-line jsx-a11y/media-has-caption */}
      <video ref={video} className="pl-video" playsInline preload="auto" muted={muted} onClick={full ? toggle : () => { if (!mini.moved.current) onExpand(time * 1000) }}
        onLoadedMetadata={(e) => { setLength(e.currentTarget.duration); if (session.start > 0) e.currentTarget.currentTime = session.start / 1000 }}
        onTimeUpdate={(e) => { setTime(e.currentTarget.currentTime); const b = e.currentTarget.buffered; setBuffered(b.length ? b.end(b.length - 1) : 0) }}
        onLoadedData={() => setStarted(true)} onPlay={() => setPlaying(true)} onPause={() => { setPlaying(false); setUp(true); save() }}
        onVolumeChange={(e) => setVolume(e.currentTarget.volume)} onWaiting={() => setWaiting(true)} onPlaying={() => { setWaiting(false); setStarted(true); setRolling(true) }} onCanPlay={() => setWaiting(false)}
        onError={() => setFailed("This browser can't play the stream yet.")} />

      {/* Until the first picture: the title and a status line, so a click is answered at once. After that, only the ring, while it rebuffers. */}
      {!failed && (waiting || !started || intro) && (
        <div className="pl-load" role="status" aria-label="Loading">
                    <svg className="pl-ring" viewBox="0 0 48 48" aria-hidden="true" data-closing={pouring || undefined}>
            <circle className="pl-ring-track" cx="24" cy="24" r="23" pathLength="100" />
            <circle className="pl-ring-arc" cx="24" cy="24" r="23" pathLength="100"
              onTransitionEnd={(e) => { if (pouring && e.propertyName === 'stroke-dasharray') setIntro(false) }} />
          </svg>
          {full && (intro || !started) && (
            <div className="pl-load-text">
              <div className="pl-load-name"><b>{session.title || 'Playing'}</b>{session.sub && <span>{session.sub}</span>}</div>
              {!started && <p className="pl-load-note">{src ? 'Buffering…' : 'Starting the stream…'}</p>}
            </div>
          )}
        </div>
      )}

      {full ? (
        <>
          <div className="pl-fade pl-top" /><div className="pl-fade pl-bottom" />

          <div className="pl-head">
            <Btn label="Back" onClick={stop}><BackIcon /></Btn>
            <div className="pl-name"><b>{session.title || 'Playing'}</b>{session.sub && <span>{session.sub}</span>}</div>
          </div>

          {hud && (
            <div className="kow-glass kow-glass--toast pl-hud" data-material="toast" data-done={hud.done || undefined} aria-hidden="true">
              <span className="pl-swap" data-icon={hud.off || hud.level === 0 ? 'muted' : 'volume'}><VolumeIcon /><MutedIcon /></span>
              <span className="pl-hud-bar"><i style={{ transform: `scaleX(${hud.off ? 0 : hud.level})` }} /></span>
              <b key={hud.n}>{hud.off ? 0 : Math.round(hud.level * 100)}</b>
            </div>
          )}
          {toast && <div className="kow-glass kow-glass--toast pl-toast" data-material="toast" role="status">{toast}</div>}

          <div className="pl-mid">
            <Btn label={`Back ${SKIP} seconds`} onClick={() => skip(-SKIP)}><span key={hop?.dir === -1 ? hop.n : 0} className="pl-hop" data-dir={hop?.dir === -1 ? -1 : undefined}><SkipBackIcon /></span></Btn>
            <Btn label={playing && !opening ? 'Pause' : 'Play'} onClick={toggle} className="pl-big"><span className="pl-swap" data-icon={playing && !opening ? 'pause' : 'play'}><PlayIcon /><PauseIcon /></span></Btn>
            <Btn label={`Forward ${SKIP} seconds`} onClick={() => skip(SKIP)}><span key={hop?.dir === 1 ? hop.n : 0} className="pl-hop" data-dir={hop?.dir === 1 ? 1 : undefined}><SkipForwardIcon /></span></Btn>
            {hop && <div className="pl-tally" data-dir={hop.dir} data-done={hop.done || undefined} aria-hidden="true"><span key={hop.n}>{hop.dir < 0 ? '−' : '+'}{hop.total}s</span></div>}
          </div>

          <div className="pl-foot" style={css}>
            <div ref={bar} className="pl-track" role="slider" tabIndex={0} aria-label="Seek" aria-valuemin={0} aria-valuemax={Math.round(length)} aria-valuenow={Math.round(shown)}
              aria-valuetext={`${stamp(shown)} of ${stamp(length)}`}
              onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); drag(e) }} onPointerMove={(e) => { if (scrub !== undefined) drag(e) }} onPointerUp={drag}>
              <i className="pl-loaded" /><i className="pl-played" /><em />
            </div>
            <div className="pl-times"><span>{stamp(shown)}</span><span>−{stamp(Math.max(0, length - shown))}</span></div>
            <div className="pl-tools">
              <Btn label="Minimise to a small window" onClick={minimize}><MiniPlayerIcon /></Btn>
              <Btn label="Playback speed" onClick={() => { const s = nextSpeed(speed); setSpeed(s); v().playbackRate = s }} className="pl-text">{speed}×</Btn>
              <div className="pl-vol">
                <Btn label={muted ? 'Unmute' : 'Mute'} onClick={() => mute()} ping={pings.mute ?? 0}><span className="pl-swap" data-icon={muted ? 'muted' : 'volume'}><VolumeIcon /><MutedIcon /></span></Btn>
                <input type="range" min={0} max={1} step={0.01} aria-label="Volume" value={muted ? 0 : volume} style={{ '--v': `${(muted ? 0 : volume) * 100}%` } as CSSProperties}
                  onChange={(e) => { const x = Number(e.target.value); v().volume = x; if (x > 0 && muted) setMuted(false) }} />
              </div>
              <span className="pl-sp" />
              {cast.can && <Btn label="Cast to a screen" onClick={cast.open}><CastIcon /></Btn>}
              <Btn label="Subtitles" onClick={() => setToast('Subtitles are not wired up yet')}><SubtitlesIcon /></Btn>
              <Btn label="Fullscreen" onClick={fullscreen} ping={pings.full ?? 0}><FullscreenIcon /></Btn>
            </div>
          </div>
        </>
      ) : (
        <div className="pl-corner" style={{ '--played': `${pct}%` } as CSSProperties}>
          <div className="pl-corner-top">
            <Btn label={['Medium window', 'Large window', 'Small window'][mini.size]!} onClick={mini.cycle} className="pl-size"><ResizeIcon level={(['small', 'medium', 'large'] as const)[mini.size]} /></Btn>
            <span className="pl-sp" />
            <Btn label="Close" onClick={stop}><CloseIcon /></Btn>
          </div>
          <div className="pl-corner-mid">
            <Btn label={`Back ${SKIP} seconds`} onClick={() => skip(-SKIP)} className="pl-more"><SkipBackIcon /></Btn>
            <Btn label={playing && !opening ? 'Pause' : 'Play'} onClick={toggle} className="pl-play">{playing && !opening ? <PauseIcon /> : <PlayIcon />}</Btn>
            <Btn label={`Forward ${SKIP} seconds`} onClick={() => skip(SKIP)} className="pl-more"><SkipForwardIcon /></Btn>
          </div>
          <div className="pl-corner-title">{session.title}</div>
          <div className="pl-corner-open"><Btn label="Open player" onClick={() => onExpand(time * 1000)}><OpenPlayerIcon /></Btn></div>
          <div className="pl-corner-line"><i /></div>
        </div>
      )}

      {failed && (
        <div className="pl-error" role="alert">
          <div><h2>Can't play this</h2><p>{failed}</p>
            <div className="pl-actions">
              <button type="button" className="btn primary" onClick={() => { setFailed(undefined); setWaiting(true); setTries((n) => n + 1) }}>Retry</button>
              <button type="button" className="btn" onClick={stop}>Close</button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}

/** The one player. It sits above the routes, so a stream outlives the page: on `#/watch/:id` it fills the window, and on
    any other page it shrinks into a corner card that keeps playing. Stop (or Back from the player page) ends it.
    `?t=` starts at a position in ms, and `?title=` and `?sub=` say what it is. `usePlay` starts something: with a
    stream already in the corner it swaps that stream and leaves the card where it is. */
export function PlayerProvider({ children }: { children: ReactNode }) {
  const { pathname, search } = useLocation()
  const navigate = useNavigate()
  const [session, setSession] = useState<Session | null>(null)
  const [stopped, setStopped] = useState<string | null>(null) // stopped on a watch route that is still showing
  const [loadingId, setLoadingId] = useState<string | null>(null)

  const watch = matchPath('/watch/:id', pathname)
  const q = new URLSearchParams(search)
  if (watch?.params.id && watch.params.id !== session?.id && watch.params.id !== stopped) {
    setSession({ id: watch.params.id, title: q.get('title') ?? '', sub: q.get('sub') ?? '', start: Number(q.get('t') ?? 0) })
  } else if (session && pathname.startsWith('/login')) {
    setSession(null) // signed out
  }
  if (stopped && !watch) setStopped(null)

  const open = (s: Session) => navigate(`/watch/${encodeURIComponent(s.id)}?${new URLSearchParams({ t: String(Math.round(s.start)), title: s.title, sub: s.sub })}`)
  const play: PlayFn = ({ id, title, sub = '', startMs = 0 }) => {
    const next = { id, title, sub, start: startMs }
    // In the corner a different title replaces the stream there; the same one opens the page.
    if (session && !watch && session.id !== id) setSession(next)
    else void open(next)
  }

  const leave = () => { if (history.length > 1) void navigate(-1); else void navigate('/') }
  return (
    <PlayContext.Provider value={play}>
      <PlayLoadingContext.Provider value={loadingId}>{children}</PlayLoadingContext.Provider>
      {session && (
        <Player key={session.id} session={session} full={!!watch}
          onMinimize={leave}
          onLoading={(on) => setLoadingId(on ? session.id : null)}
          onStop={() => { setSession(null); if (watch) { setStopped(session.id); leave() } }}
          onExpand={(at) => void open({ ...session, start: at })} />
      )}
    </PlayContext.Provider>
  )
}
