import { trackNote } from './trackNote'
import { useCallback, useContext, useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode, type RefObject } from 'react'
import { matchPath, useLocation, useNavigate } from 'react-router'
import { queryOptions, useQuery, useQueryClient } from '@tanstack/react-query'
import { ApiError, AudioIcon, BackIcon, CastIcon, FullscreenIcon, MiniPlayerIcon, MutedIcon, OpenPlayerIcon, PauseIcon, PlayIcon, ResizeIcon, SkipBackIcon, SkipForwardIcon, CloseIcon, Menu, Preview, QualityIcon, SubtitlesIcon, VolumeIcon, getConfig, usePhoneLayout } from '@kow/shared'
import { KeyList } from '../help/KeyList'
import { loadFiles } from '../title/api'
import { demoFile, isDemo } from '../title/demo'
import { PROFILE, QUALITIES, requestPlayback, saveProgress, loadSubtitle, saveSubtitle, loadItemAudio, saveItemAudio, clearItemAudio, clearItemSubtitle, type Quality, type SubtitlePick } from '../title/playback'
import { audioChoices, subtitleChoices } from '../title/specs'

import { OpenItemContext, PlayContext, PlayLoadingContext, useRawPlay, type PlayFn } from './context'
import { findNext } from './upNext'
import { UpNextPrompt } from './UpNextPrompt'
import { clampBox, heightOf, sizeIndex, sizes, type Box } from './mini'
import { luminance, scrimFor } from './scrim'
import { attachPlayback } from './engine'
import { PREPARING_TEXT, PrepareAborted, PrepareTimeout, startWhenPrepared } from './preparing'
import { mediaFailure, type PlaybackFailure } from './mediaError'
import { isSourceUnavailable, sourceUnavailableText } from './sourceUnavailable'
import { Subtitles } from './subtitles/Subtitles'
import { ManifestSubtitles } from './subtitles/ManifestSubtitles'
import { isStreamSubtitle, streamTrackIndex } from './subtitles/streamTrack'
import { absoluteSegments, type SubtitleSegments } from './subtitles/feed'
import { fraction, nextSpeed, stamp } from './time'
import { TransportContext, createLocalTransport } from './transport'
import { useLounge } from '../lounge/useLounge'
import { useLoungeSession } from '../lounge/session'
import { LoungeWidget } from '../lounge/LoungeWidget'
import { RoomClock } from '../lounge/RoomClock'
import { canControl, findMe, sameId } from '../lounge/roster'
import { MemberStrip, PlayerLounge } from '../lounge/PlayerLounge'
import { useRoomPresence } from '../lounge/presence'
import './PlayerHost.css'

const IDLE_MS = 3000
const SKIP = 10
const SAVE_MS = 10_000
const SEEK_SAVE_MS = 400 // a seek is saved once no other follows it for this long (a held arrow key, a drag)
/** The loading screen on every way into the player page, however ready the stream already is: the ring turns for one whole
    turn (`--dur-loop`), then closes into a circle (`--dur-base`) and the play button takes its place. */
const TURN_MS = 1100
const CLOSE_MS = 220
/** True for a place where keys type text: a text input, a textarea, a select or editable content. Not the volume slider. */
const isTextEntry = (target: EventTarget | null) => {
  if (!(target instanceof Element)) return false
  if (target.closest('textarea, select, [contenteditable]:not([contenteditable="false"])')) return true
  const input = target.closest('input')
  return !!input && !['range', 'checkbox', 'radio', 'button', 'submit', 'reset', 'color', 'file'].includes(input.type)
}
const ROOM_HOLD_MAX = 15_000 // the longest the loading screen waits for a Lounge Room's sync
const FADE_MS = 220 // the picture's fade-in (`--dur-base`), before it starts playing
const HOLD_MS = 300 // how long the play button stays over the picture once it is playing, before it bounces out
const POP_MS = 380 // the bounce out (`--dur-slow`)
const TALLY_MS = 900 // taps closer together than this add up in the skipped total
const TALLY_FADE_MS = 220 // the total's fade-out (`--dur-base`)
const LATE_MS = 700 // how long a shortcut's animations wait for the controls to come up (`--dur-base`), plus their own time

/** What is playing. The id is moss's item id; the rest is what the page says about it. */
/** The subtitle moss chose: a text track (ass, vtt) in segments, or a pgs track as one raw document. */
interface ShownSubtitle { format: 'ass' | 'pgs' | 'vtt'; segments?: SubtitleSegments; url?: string }

/** The demo's ASS track, served as segments from the app's own files: a playlist with one segment as long as the demo video,
    the script header, and that segment's `Dialogue:` lines. */
const DEMO_SUBTITLE: ShownSubtitle = {
  format: 'ass',
  segments: {
    playlist_url: './demo/subtitles/playlist.m3u8',
    segment_url: './demo/subtitles/{index}.ass',
    first_index: 0,
    lookback_ms: 30000,
    header_url: './demo/subtitles/header.ass',
  },
}

interface Session { id: string; title: string; sub: string; start: number; subtitle?: SubtitlePick }

/** The item's files and kind: the menus read the files, an error message reads the kind. */
const filesQuery = (id: string) => queryOptions({ queryKey: ['files', id], queryFn: () => loadFiles(id), retry: false, staleTime: Infinity })

/** A round glass button: its own pane floating over the picture, never inside another glass. */
/** Keys that answer with an animation on the controls. */
const SHORTCUTS: Record<string, true> = { ' ': true, k: true, j: true, l: true, ArrowLeft: true, ArrowRight: true, m: true, f: true }
const PLAYER_KEYS: [string, string][] = [
  ['?', 'Show keyboard shortcuts'], ['Space / K', 'Play or pause'], ['J / L', 'Back or forward 10 seconds'],
  ['← / →', 'Back or forward 5 seconds'], ['↑ / ↓', 'Adjust volume'], ['M', 'Mute or unmute'],
  ['F', 'Fullscreen'], ['A', 'Audio'], ['S', 'Subtitles'], ['V', 'Video quality'],
  ['I', 'Miniplayer'], ['C', 'AirPlay / Cast'], ['⇧P', 'Previous episode · Coming soon'],
  ['⇧N', 'Next episode · Coming soon'], ['Esc', 'Close a menu or stop playback'],
]

function Btn({ label, onClick, className = '', ping, tip, disabled, on, children }: { label: string; onClick: () => void; className?: string; ping?: number; tip?: boolean; disabled?: boolean; on?: boolean; children: ReactNode }) {
  return (
    <button type="button" className={`kow-glass kow-glass--control pl-btn ${className}`} data-material="control" data-on={on || undefined} aria-label={label} title={disabled ? 'Only the host can do this' : tip ? undefined : label} disabled={disabled} onClick={onClick}>
      {/* Every use of the button (a click or its shortcut) replays a press: `ping` counts them. */}
      {ping === undefined ? children : <span key={ping} className="pl-ping" data-on={ping ? '' : undefined}>{children}</span>}
      {/* `tip`: the name in a tooltip of our own, below the button, shown at once on hover or keyboard focus. */}
      {tip && <span className="pl-tip" aria-hidden="true" data-material="tip">{label}</span>}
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
    let skippedHighResolution = false
    const measure = () => {
      const v = video.current, host = root.current
      if (!v || !host || v.readyState < 2 || !v.videoWidth) return
      // Safari can spend hundreds of milliseconds reading back a 4K video frame even into a tiny canvas.
      // Keep the CSS scrim instead of blocking player controls on high-resolution video.
      if (v.videoWidth * v.videoHeight > 1920 * 1080) {
        if (!skippedHighResolution) host.querySelectorAll<HTMLElement>('.pl-btn').forEach((el) => el.style.removeProperty('--pl-scrim'))
        skippedHighResolution = true
        return
      }
      skippedHighResolution = false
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
  const [wireless, setWireless] = useState(false)
  useEffect(() => {
    const el = video.current
    if (!el) return
    const apple = 'webkitShowPlaybackTargetPicker' in el
    const onApple = (e: Event) => setCan((e as Event & { availability?: string }).availability === 'available')
    const onWireless = () => setWireless(!!(el as HTMLVideoElement & { webkitCurrentPlaybackTargetIsWireless?: boolean }).webkitCurrentPlaybackTargetIsWireless)
    // Safari has both APIs and reports AirPlay screens through its own; the Remote Playback callback there can say
    // "none" after AirPlay said "available" and hide the button, so Safari listens to AirPlay alone.
    if (apple) {
      el.addEventListener('webkitplaybacktargetavailabilitychanged', onApple)
      el.addEventListener('webkitcurrentplaybacktargetiswirelesschanged', onWireless)
    }
    let id: number | undefined
    if (!apple) el.remote?.watchAvailability(setCan).then((n) => { id = n }).catch(() => {})
    return () => {
      if (apple) {
        el.removeEventListener('webkitplaybacktargetavailabilitychanged', onApple)
        el.removeEventListener('webkitcurrentplaybacktargetiswirelesschanged', onWireless)
      }
      if (id !== undefined) void el.remote?.cancelWatchAvailability(id).catch(() => {})
    }
  }, [video])
  const open = () => {
    const el = video.current as (HTMLVideoElement & { webkitShowPlaybackTargetPicker?: () => void }) | null
    if (!el) return
    if (el.webkitShowPlaybackTargetPicker) el.webkitShowPlaybackTargetPicker()
    else void el.remote?.prompt().catch(() => {})
  }
  // Safari's AirPlay picker: the button then says AirPlay.
  const airplay = typeof HTMLVideoElement !== 'undefined' && 'webkitShowPlaybackTargetPicker' in HTMLVideoElement.prototype
  return { can, open, wireless, airplay }
}

/** While the page's own subtitle layers are not on the screen, the stream's own subtitle rendition shows instead: on an
    AirPlay screen, and in Safari's own full-screen player on an iPhone (it has no element Fullscreen API). The stream lists
    every text track the server serves, so the one that matches the viewer's pick (`active`, a file track number; 0 for
    none) goes to `showing` and the rest to `disabled`. A new pick only changes which one shows; the stream is not reloaded.
    Everything goes back to `disabled` when the picture returns. Picture tracks need no help: they are burned into the
    stream whenever they are picked (vod burns in only image subtitles, never text), and are never among `text`. */
export function useStreamSubtitles(video: RefObject<HTMLVideoElement | null>, away: boolean, text: readonly { number: number; language?: string }[], active: number) {
  useEffect(() => {
    const el = video.current
    if (!el || !away) return
    const tracks = el.textTracks
    const show = () => {
      const list = Array.from(tracks)
      const at = streamTrackIndex(list, text, active)
      list.forEach((t, i) => { if (isStreamSubtitle(t)) t.mode = i === at ? 'showing' : 'disabled' })
    }
    show()
    tracks.addEventListener('addtrack', show)
    return () => {
      tracks.removeEventListener('addtrack', show)
      for (const t of Array.from(tracks)) if (isStreamSubtitle(t)) t.mode = 'disabled'
    }
  }, [video, away, text, active])
}

/** True while the video is in Safari's own full-screen player (iPhone: `webkitEnterFullscreen`). */
export function useNativeFullscreen(video: RefObject<HTMLVideoElement | null>): boolean {
  const [on, setOn] = useState(false)
  useEffect(() => {
    const el = video.current
    if (!el) return
    const begin = () => setOn(true)
    const end = () => setOn(false)
    el.addEventListener('webkitbeginfullscreen', begin)
    el.addEventListener('webkitendfullscreen', end)
    return () => { el.removeEventListener('webkitbeginfullscreen', begin); el.removeEventListener('webkitendfullscreen', end) }
  }, [video])
  return on
}

/** Full screen: the element Fullscreen API on the player (desktop, iPad, Android, with kow's controls), else Safari's
    own video player on an iPhone, which has no element Fullscreen API. Decided by the APIs, not the browser's name. */
export function enterFullscreen(root: HTMLElement | null, video: HTMLVideoElement | null): void {
  if (document.fullscreenEnabled && root && typeof root.requestFullscreen === 'function') { void root.requestFullscreen().catch(() => {}); return }
  const v = video as (HTMLVideoElement & { webkitEnterFullscreen?: () => void }) | null
  if (v && typeof v.webkitEnterFullscreen === 'function') v.webkitEnterFullscreen()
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
  const [helpOpen, setHelpOpen] = useState(false)
  const queryClient = useQueryClient()
  const video = useRef<HTMLVideoElement>(null)
  const root = useRef<HTMLDivElement>(null)
  const bar = useRef<HTMLDivElement>(null)
  const idle = useRef<number>(0)
  const cast = useCast(video)
  const phone = usePhoneLayout()
  const inRoom = useContext(TransportContext)
  const lounge = useLounge()
  // The room drives only the player of its own title. Any other title plays on its own: the room's device is away, as when
  // the room's mini player is closed (the driver never attaches to this element).
  // A room the page entered by itself (a reload, a sign-in) drives no player until the person joins (`claim`).
  const roomSession = useLoungeSession()
  const driven = !lounge?.room || (sameId(lounge.room.item_id, session.id) && !roomSession.entered?.auto)
  const make = driven ? inRoom : createLocalTransport
  const reportFailure = useRef(lounge?.reportFailure)
  useEffect(() => { reportFailure.current = lounge?.reportFailure })
  // The transport only reads the ref when a command runs, never during render.
  // eslint-disable-next-line react-hooks/refs
  const transport = useMemo(() => make(() => video.current), [make])
  useRoomPresence(session.id, driven)

  const demo = isDemo(session.id)
  // Outside a Lounge Room an episode that ends offers the next one (in a room, moss runs Up Next).
  const playTitle = useRawPlay()
  const solo = !(driven && lounge?.room)
  const [ended, setEnded] = useState(false)
  const [nextDeclined, setNextDeclined] = useState(false)
  const nextUp = useQuery({ queryKey: ['next-episode', session.id], queryFn: () => findNext(session.id), enabled: !demo && solo, retry: false, staleTime: 60_000 })
  const playNext = () => { const n = nextUp.data; if (n) { save(); playTitle({ id: n.id, title: n.title, sub: n.sub }) } }
  const [fetched, setFetched] = useState<{ url: string }>()
  const src = demo ? './demo/sample.webm' : fetched?.url
  const [failed, setFailed] = useState<PlaybackFailure>()
  const [tries, setTries] = useState(0)
  const [preparing, setPreparing] = useState(false) // moss answered `preparing`: the file's first probe still runs
  const [playing, setPlaying] = useState(false)
  const [waiting, setWaiting] = useState(true)
  const [seeking, setSeeking] = useState(false) // a seek is under way: the picture holds its last frame, with the ring over it, until the new place plays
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
  const [holdOver, setHoldOver] = useState(false) // the room hold (below) ran out
  if (full !== wasFull) { setWasFull(full); if (full) { setIntro(true); setSettled(false); setOpening('in'); setRolling(false); setHoldOver(false) } }
  // In a Lounge Room the loading screen stays until the picture shows what the room shows: a joiner does not see the
  // warm-up and the seeks that bring it there. After ROOM_HOLD_MAX it ends anyway.
  const roomHold = driven && !!lounge?.room && !lounge.inPlace
  useEffect(() => {
    if (!roomHold || !started || !intro) return
    const t = window.setTimeout(() => setHoldOver(true), ROOM_HOLD_MAX)
    return () => window.clearTimeout(t)
  }, [roomHold, started, intro])
  const holding = roomHold && !holdOver
  const pouring = intro && started && settled && !holding
  const resume = useRef(true) // whether to play when the loading screen ends
  const [time, setTime] = useState(0)
  const [length, setLength] = useState(0)
  const [buffered, setBuffered] = useState(0)
  const [speed, setSpeed] = useState(1)
  // Quality and the subtitle track are choices of a playback request. A new quality is a new stream: the picture keeps playing the
  // loaded one until the new one is ready, then picks up where it was. `applied` is what the loaded stream was asked for (null
  // while none is), `handoff` is where to resume. A new subtitle track alone only swaps the subtitle: the stream plays on.
  const [quality, setQuality] = useState<Quality>('original')
  const [noOriginal, setNoOriginal] = useState(false) // moss declined the file as it is, so only converted streams are offered
  const [pick, setPick] = useState<SubtitlePick | undefined>(session.subtitle) // the viewer's pick; until there is one, their saved settings decide
  const [sessionSubtitle, setSessionSubtitle] = useState(session.subtitle)
  if (session.subtitle !== sessionSubtitle) {
    setSessionSubtitle(session.subtitle)
    if (session.subtitle) setPick(session.subtitle)
  }
  const [audioPick, setAudioPick] = useState<string>() // the viewer's audio language; until there is one, their saved settings decide
  const [stream, setStream] = useState<{ mode: 'remux' | 'transcode'; reason?: string; processing?: { video?: 'remux' | 'transcode'; audio?: 'remux' | 'transcode' } }>() // how moss is serving the loaded stream
  const [activeAudio, setActiveAudio] = useState(0) // the number of the audio track moss chose for the loaded stream
  const applied = useRef<{ quality: Quality; pick: SubtitlePick | undefined; audio: string | undefined } | null>(null)
  const handoff = useRef<{ at: number; play: boolean } | null>(null)
  const want = useRef<number | undefined>(undefined) // the track number the viewer picked, to tell when moss chose another one
  const wantAudio = useRef<number | undefined>(undefined)
  // The subtitle moss chose for this stream (null when it chose none), and the number of the track that shows (0 for none).
  // A text track (ass, vtt) comes in segments; a pgs track is one raw document at `url`, which kow does not draw.
  const [subtitle, setSubtitle] = useState<ShownSubtitle | null>(null)
  const [activeSub, setActiveSub] = useState(() => (demo ? demoFile.tracks.find((t) => t.type === 'subtitle')?.number ?? 0 : 0))
  const sub = demo ? (activeSub ? DEMO_SUBTITLE : null) : subtitle
  const files = useQuery(filesQuery(session.id))
  const choices = subtitleChoices(files.data?.files.find((f) => f.playable) ?? files.data?.files[0])
  const savedSubtitle = useQuery({ queryKey: ['item-subtitle', session.id], queryFn: () => loadSubtitle(session.id), enabled: !demo, retry: false })
  const savedAudio = useQuery({ queryKey: ['item-audio', session.id], queryFn: () => loadItemAudio(session.id), enabled: !demo, retry: false })
  const [initialPick, setInitialPick] = useState(false)
  useEffect(() => {
    if (initialPick || (!demo && (savedSubtitle.isPending || savedAudio.isPending || files.isPending))) return
    // Initialize once after both the saved choice and the current file have loaded.
    // eslint-disable-next-line react-hooks/set-state-in-effect
    setInitialPick(true)
    if (savedAudio.data) setAudioPick(savedAudio.data)
    if (session.subtitle || !savedSubtitle.data) return
    const saved = savedSubtitle.data
    const file = files.data?.files.find((f) => f.playable) ?? files.data?.files[0]
    if ('off' in saved.pick || (file?.id === saved.fileId && choices.some((c) => ('track' in saved.pick && !c.picture && c.number === saved.pick.track) || ('burn' in saved.pick && c.picture && c.number === saved.pick.burn)))) setPick(saved.pick)
  }, [demo, savedSubtitle.isPending, savedSubtitle.data, savedAudio.isPending, savedAudio.data, files.isPending, files.data, session.subtitle]) // eslint-disable-line react-hooks/exhaustive-deps

  // Moss picks an audio track by language, so a track without one cannot be asked for. The menu shows only when there is a choice.
  const audios = audioChoices(files.data?.files.find((f) => f.playable) ?? files.data?.files[0])
  const file = files.data?.files.find((f) => f.playable) ?? files.data?.files[0]
  const fits = (codec: string | undefined, allowed: string[]) => !codec || allowed.includes(codec.toLowerCase())
  const videoCodec = file?.tracks.find((t) => t.type === 'video')?.codec
  const audioCodec = file?.tracks.find((t) => t.type === 'audio' && t.number === activeAudio)?.codec
  const videoWhy = stream?.reason === 'quality' ? 'lower quality chosen' : stream?.reason === 'burn_subtitle' ? 'subtitles burned in' : stream?.reason === 'codec_unsupported' && !fits(videoCodec, PROFILE.video_codecs) ? `${videoCodec!.toUpperCase()} isn't supported` : undefined
  const audioWhy = stream?.reason === 'codec_unsupported' && !fits(audioCodec, PROFILE.audio_codecs) ? `${audioCodec!.toUpperCase()} isn't supported` : undefined
  const videoNote = trackNote(stream, 'video', videoWhy)
  // A file this client cannot decode as it is has no Original to offer: moss converts it whatever the quality, so the menu starts at the presets.
  const originalBlocked = noOriginal || stream?.reason === 'codec_unsupported' || !fits(videoCodec, PROFILE.video_codecs) || !fits(audioCodec, PROFILE.audio_codecs)
  const qualities = originalBlocked ? QUALITIES.filter((q) => q.id !== 'original') : QUALITIES
  // The stream moss converted without a preset is the top one on offer, so that is the entry the menu shows as playing.
  const shownQuality = originalBlocked && quality === 'original' ? qualities[0]?.id : quality
  const audioNote = trackNote(stream, 'audio', audioWhy)
  const [muted, setMuted] = useState(false)
  const [volume, setVolume] = useState(1) // the video's own volume, kept in step by its volumechange event
  const [up, setUp] = useState(true)
  const [toast, setToast] = useState<string | undefined>(() => (session.start > 1000 ? `Resuming at ${stamp(session.start / 1000)}` : undefined))
  // The room closed under this viewer (the host ended it, or they were removed): say so where they are looking. The
  // picture plays on solo.
  const farewell = useLoungeSession().farewell
  const [shownFarewell, setShownFarewell] = useState(farewell)
  if (farewell !== shownFarewell) { setShownFarewell(farewell); if (farewell) setToast(farewell) }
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

  // The stream lists every text subtitle track, so a native player that draws the stream's own (an AirPlay screen, Safari's
  // own full-screen player) can show whichever the viewer picks without a new stream. Neither reloads the stream.
  const nativeFull = useNativeFullscreen(video)
  const away = cast.wireless || nativeFull
  const textSubs = useMemo(() => subtitleChoices(file).filter((c) => !c.picture), [file])
  useStreamSubtitles(video, away, textSubs, sub ? activeSub : 0)
  useEffect(() => {
    const was = applied.current
    if (demo || !initialPick || (was && was.quality === quality && was.audio === audioPick && JSON.stringify(was.pick) === JSON.stringify(pick))) return
    let live = true
    const stop = new AbortController()
    let told = false
    const choice = { quality, subtitle: pick, audio: audioPick }
    startWhenPrepared(() => requestPlayback(session.id, choice), stop.signal, () => {
      setPreparing(true)
      if (was && !told) setToast(PREPARING_TEXT) // a stream already plays: the loading screen is not up
      told = true
    })
      .then((res) => {
        if (!live) return
        setPreparing(false)
        const el = video.current
        // A new quality or a burned-in track is a new picture; a text document only swaps subtitles.
        const burnOf = (p: SubtitlePick | undefined) => (p && 'burn' in p ? p.burn : undefined)
        const restream = !was || was.quality !== quality || was.audio !== audioPick || burnOf(was.pick) !== burnOf(pick)
        // With transcoding off the server plays the file as it is whatever was asked; keep the stream that is loaded.
        if (was && was.quality !== quality && quality !== 'original' && res.mode === 'remux') {
          setQuality(was.quality)
          setToast("This server can't change the quality")
          return
        }
        if (was && restream && el) handoff.current = { at: el.currentTime, play: !el.paused }
        applied.current = { quality, pick, audio: audioPick }
        setActiveAudio(res.tracks.audio)
        setStream({ mode: res.mode, reason: res.transcode_reason, processing: res.processing })
        if (wantAudio.current && wantAudio.current !== res.tracks.audio) setToast('The server chose another track in that language')
        wantAudio.current = undefined
        const base = getConfig().apiBase
        const s = res.subtitle
        setSubtitle(!s ? null : s.segments ? { format: s.format, segments: absoluteSegments(s.segments, base) } : { format: s.format, url: s.url === undefined ? undefined : `${base}${s.url}` })
        const shown = res.tracks.subtitle ?? burnOf(pick) ?? 0
        setActiveSub(shown)
        if (want.current && want.current !== shown && burnOf(pick) === undefined) setToast(shown ? 'The server chose another subtitle track' : 'The server has no subtitles it can show for that track')
        want.current = undefined
        if (restream) { setFailed(undefined); setFetched({ url: `${getConfig().apiBase}${res.url}` }) } // a new stream supersedes the error on the old one
      })
      .catch((err) => {
        if (!live || err instanceof PrepareAborted) return
        setPreparing(false)
        if (!was) {
          const code = err instanceof ApiError ? err.code : undefined
          // Moss declined the file as it is: start a converted stream instead, and stop offering Original. If that is declined too, the
          // error below says why.
          if (code === 'cannot_play' && quality === 'original') {
            setNoOriginal(true)
            setQuality('1080p')
            return
          }
          const fail = (message: string) => {
            setFailed({ message })
            reportFailure.current?.(message)
          }
          // The file's source is gone or down: say why, as an episode or a film. The kind comes with the files, which
          // are loaded or on their way. No retry: the source comes back only when someone acts.
          if (isSourceUnavailable(err)) {
            void queryClient.fetchQuery(filesQuery(session.id))
              .then((f) => f.kind, () => undefined)
              .then((kind) => { if (live) fail(sourceUnavailableText(err, kind)) })
            return
          }
          fail(err instanceof PrepareTimeout ? err.message
            : code === 'probe_failed' ? 'Failed to probe this file. Try again.'
            : err instanceof ApiError && code === 'cannot_play' ? err.message
            : "The server didn't start the stream. Check that it is reachable.")
          return
        }
        setQuality(was.quality)
        setPick(was.pick)
        setAudioPick(was.audio)
        wantAudio.current = undefined
        setToast(was.quality !== quality ? "Couldn't change the quality" : was.audio !== audioPick ? "Couldn't change the audio" : "Couldn't change the subtitles")

      })
    return () => { live = false; stop.abort(); setPreparing(false) }
  }, [session.id, tries, demo, quality, pick, audioPick, initialPick, queryClient])

  const seekSave = useRef<number | undefined>(undefined)
  const save = useCallback(() => {
    const el = video.current
    // Position 0 counts only after a seek to it: a stream that has not started is at 0 too.
    const seeked = seekSave.current !== undefined
    window.clearTimeout(seekSave.current)
    seekSave.current = undefined
    if (!el || demo || lounge?.passOnly || !el.duration || (!el.currentTime && !seeked)) return
    void saveProgress(session.id, Math.round(el.currentTime * 1000), Math.round(el.duration * 1000)).then(() => {
      void queryClient.invalidateQueries({ queryKey: ['progress', session.id] })
      void queryClient.invalidateQueries({ queryKey: ['series-progress'] })
    }).catch(() => {})
  }, [session.id, demo, queryClient, lounge?.passOnly])

  const saveSeek = () => {
    window.clearTimeout(seekSave.current)
    seekSave.current = window.setTimeout(save, SEEK_SAVE_MS)
  }
  // Save when the page goes away. A phone can drop a hidden page without another event, so hiding it counts.
  useEffect(() => {
    const onHide = () => { if (document.visibilityState === 'hidden') save() }
    document.addEventListener('visibilitychange', onHide)
    window.addEventListener('pagehide', save)
    return () => {
      document.removeEventListener('visibilitychange', onHide)
      window.removeEventListener('pagehide', save)
    }
  }, [save])
  useEffect(() => () => window.clearTimeout(seekSave.current), [session.id])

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
    return attachPlayback(el, src, !demo, setFailed)
  }, [src, demo, fetched])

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
    transport.pause('auto')
  }, [intro, transport])
  // ...and once the screen is gone the picture fades in (`--dur-base` on .pl-video) and only then starts.
  useEffect(() => {
    const el = video.current
    if (!el || intro || !started) return
    const reduce = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    const ts: number[] = []
    const later = (fn: () => void, ms: number) => { ts.push(window.setTimeout(fn, reduce ? 0 : ms)) }
    // Paused when it arrived (or the user paused during the fade): there is nothing to fade out, hand over the controls.
    if (!resume.current) later(() => setOpening(false), 0)
    // A Lounge Room that is paused resolves the play without starting the picture: the room decides, so hand over the controls.
    later(() => { if (el.paused && resume.current) void transport.play('auto').then(() => { if (el.paused) setOpening(false) }, () => {
      // A browser that won't start the sound unasked still starts the picture, muted; the volume button turns it back on.
      setMuted(true)
      el.muted = true
      void transport.play('auto').catch(() => {})
    }) }, FADE_MS)
    return () => ts.forEach((t) => window.clearTimeout(t))
  }, [intro, started, transport])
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

  const mini = useMiniBox(root, !full)
  // Entering the player page puts focus on the player, so the keys work without a click first.
  useEffect(() => { if (full) root.current?.focus({ preventScroll: true }) }, [full])
  useScrim(video, root, full && (up || !playing))
  useZoomCompensation(root)

  // Mouse, touch and keys bring the controls up, except while the page is opening: its play button has the screen to itself
  // until it is gone, so a mouse that keeps moving cannot bring the controls in, out and in again.
  const menuUp = useRef(false) // a menu is open: the controls stay, or the button it hangs from would vanish under it
  // A move during the opening is kept: when the opening ends within IDLE_MS of it, the controls come up at once, so a
  // pointer that moved then can press a button (hidden controls take no taps).
  const movedAt = useRef(0)
  const wake = () => {
    if (opening) { movedAt.current = Date.now(); return }
    setUp(true)
    window.clearTimeout(idle.current)
    idle.current = window.setTimeout(() => { if (video.current && !video.current.paused && !menuUp.current) setUp(false) }, IDLE_MS)
  }
  useEffect(() => { idle.current = window.setTimeout(() => setUp(false), IDLE_MS); return () => window.clearTimeout(idle.current) }, [])
  useEffect(() => {
    if (opening !== false || !movedAt.current) return
    const since = Date.now() - movedAt.current
    movedAt.current = 0
    if (since < IDLE_MS) wake()
  }, [opening]) // eslint-disable-line react-hooks/exhaustive-deps -- only the end of the opening matters

  const v = () => video.current!
  // Grace period: while the loading screen and the opening play button are still at it, a click or a space cannot pause
  // the picture that has just started (a click before it starts, when the browser held it back, still starts it).
  const locked = intro || (opening !== false && playing)
  // While a seek or a rebuffer shows the ring, the play and skip buttons stay away so they do not sit on it. A click on the picture
  // then pauses, and the paused picture stays paused when the load ends: the buttons come back (`peek`) until it plays again.
  const [peek, setPeek] = useState(false)
  const ringing = started && !intro && (seeking || waiting)
  const hush = ringing && !peek
  if (!ringing && peek) setPeek(false)
  const pauseLoading = () => {
    transport.pause('user')
    if (handoff.current) handoff.current.play = false // a quality change still loading must not start playing either
    setPeek(true)
  }
  // In a room where only the host controls playback, the play, skip and seek controls are off for everyone else.
  const hostOnly = driven && !!lounge?.room && !canControl(lounge.room, findMe(lounge.members, lounge.memberId))
  const toggle = () => { if (locked) return; const el = v(); if (el.paused) void transport.play('user'); else transport.pause('user') }
  // A touch (or pen) tap on the picture only shows or hides the controls; play and pause stay on the play button. A mouse
  // click still plays or pauses. Whether the controls were up is read when the finger goes down.
  const tap = useRef<{ touch: boolean; wasUp: boolean }>({ touch: false, wasUp: false })
  const onPicture = () => {
    if (!tap.current.touch) { if (hush) pauseLoading(); else toggle(); return }
    if (tap.current.wasUp) { window.clearTimeout(idle.current); setUp(false) } else wake()
  }
  const skip = (by: number) => {
    setTime(transport.skip(by, 'user'))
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
    if (document.fullscreenElement) void document.exitFullscreen(); else enterFullscreen(root.current, video.current) }
  const stop = () => {
    save()
    if (document.fullscreenElement) void document.exitFullscreen()
    onStop()
  }
  const pickQuality = (q: Quality) => {
    if (q === quality || q === shownQuality) return
    setQuality(q)
  }
  const pickSub = (c: { number: number; language?: string; picture: boolean } | 'off') => {
    const n = c === 'off' ? 0 : c.number
    if (demo) { setActiveSub(n); return }
    want.current = n === activeSub ? undefined : n || undefined
    const next: SubtitlePick = c === 'off' ? { off: true } : c.picture ? { burn: c.number } : { track: c.number }
    setPick(next)
    void saveSubtitle(session.id, next, file?.id).then(() => queryClient.invalidateQueries({ queryKey: ['item-subtitle', session.id] })).catch(() => setToast("Couldn't save subtitle choice"))
  }
  const pickAudio = (a: { number: number; language: string }) => {
    if (a.number === activeAudio && audioPick === a.language) return
    void saveItemAudio(session.id, a.language).catch(() => setToast("Couldn't save audio choice"))
    wantAudio.current = a.number
    setAudioPick(a.language)
  }
  const useDefaultAudio = () => {
    setAudioPick(undefined)
    void clearItemAudio(session.id).catch(() => setToast("Couldn't save audio choice"))
  }
  const useDefaultSubtitle = () => {
    setPick(undefined)
    void clearItemSubtitle(session.id).then(() => queryClient.invalidateQueries({ queryKey: ['item-subtitle', session.id] })).catch(() => setToast("Couldn't save subtitle choice"))
  }
  const minimize = () => { if (document.fullscreenElement) void document.exitFullscreen(); save(); onMinimize() }

  const key = (e: KeyboardEvent) => {
    if (helpOpen) {
      if (e.key === '?') { e.preventDefault(); setHelpOpen(false) }
      return
    }
    if (e.ctrlKey || e.metaKey || e.altKey) return
    // A text field (the Lounge invite search) keeps every key: typing is not a shortcut.
    if (isTextEntry(e.target)) return
    // Space always pauses and plays, whatever has focus; Enter still presses the focused button. (An open menu stops its own
    // keys before they get here, so Space still picks the menu's focused row.)
    if ((e.target as HTMLElement).closest('button') && e.key === 'Enter') return
    if ((e.target as HTMLElement).closest('input') && ['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) { wake(); return } // the volume slider takes its own keys
    // A menu button opens on the arrows and closes on Escape: those keys are the menu's, not volume or Stop.
    if ((e.target as HTMLElement).closest('[aria-haspopup="menu"]') && (e.key === 'ArrowUp' || e.key === 'ArrowDown' || (e.key === 'Escape' && (e.target as HTMLElement).closest('[aria-expanded="true"]')))) { wake(); return }
    // Controls that are hidden come up first, showing the icon as it is; only then does the shortcut's animation play.
    if (!opening && !(up || !playing) && e.key in SHORTCUTS) {
      setLate(true)
      window.clearTimeout(lateTimer.current)
      lateTimer.current = window.setTimeout(() => setLate(false), LATE_MS)
    }
    const openControl = (label: string, unavailable: string) => {
      const button = root.current?.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)
      if (!button) { setToast(unavailable); return }
      button.focus()
      button.click()
    }
    const map: Record<string, () => void> = {
      ' ': toggle, k: toggle, j: () => skip(-SKIP), l: () => skip(SKIP), ArrowLeft: () => skip(-5), ArrowRight: () => skip(5),
      ArrowUp: () => nudge(0.1), ArrowDown: () => nudge(-0.1),
      m: () => mute(true), f: fullscreen, Escape: stop, // in browser fullscreen, Esc only leaves fullscreen first
      '?': () => setHelpOpen(true),
      a: () => openControl('Audio', 'No other audio tracks for this title'),
      s: () => openControl('Subtitles', 'No subtitles for this title'),
      v: () => openControl('Video quality', 'Video quality is unavailable'),
      i: minimize, c: () => { if (cast.can) cast.open(); else setToast('AirPlay / Cast is unavailable') },
    }
    const act = map[e.key]
    if (act) { e.preventDefault(); act() }
    wake()
  }

  // A button presses on the key's release; Space was already spent on pausing, so it must not press the focused button too.
  const spaceUp = (e: KeyboardEvent) => { if (e.key === ' ' && !isTextEntry(e.target) && !(e.target as HTMLElement).closest('[role="menu"]')) e.preventDefault() }

  const drag = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (hostOnly) return
    const r = bar.current!.getBoundingClientRect()
    const f = fraction(e.clientX, r.left, r.width)
    setScrub(f)
    // The bar follows `time`, which only moves on the video's next timeupdate; set it now so it stays where the viewer clicked.
    if (e.type === 'pointerup') { transport.seek(f * length, 'user'); setTime(f * length); setScrub(undefined) }
  }

  const shown = scrub !== undefined ? scrub * length : time
  const pct = length ? (shown / length) * 100 : 0
  const css = { '--played': `${pct}%`, '--loaded': `${length ? (buffered / length) * 100 : 0}%` } as CSSProperties

  return (
    // eslint-disable-next-line jsx-a11y/no-static-element-interactions
    <div ref={root} className="pl" data-mode={full ? 'full' : 'mini'} data-up={!!failed || up || !playing || (opening && opening !== 'gone') || undefined} data-opening={opening || undefined} data-locked={locked || undefined} data-hush={hush || undefined} data-late={late || undefined} data-boot={started && !intro ? undefined : ''} data-pour={pouring ? '' : undefined} data-failed={failed ? '' : undefined}
      style={full ? undefined : mini.style} onPointerDown={full ? undefined : mini.start}
      onPointerMove={full ? (e) => { if (e.pointerType === 'mouse') wake() } : undefined} onKeyDown={full ? key : undefined} onKeyUp={full ? spaceUp : undefined} tabIndex={-1} aria-label="Player">
      {/* Subtitles are drawn by their own layer, never as a native track. */}
      {/* eslint-disable-next-line jsx-a11y/media-has-caption */}
      <video ref={video} className="pl-video" playsInline preload="auto" muted={muted}
        onPointerDown={full ? (e) => { tap.current = { touch: e.pointerType === 'touch' || e.pointerType === 'pen', wasUp: up } } : undefined}
        onClick={full ? onPicture : () => { if (!mini.moved.current) onExpand(time * 1000) }}
        onLoadedMetadata={(e) => {
          const el = e.currentTarget
          setLength(el.duration)
          const h = handoff.current
          handoff.current = null
          const at = h ? h.at : session.start / 1000
          if (at > 0) transport.seek(at, 'auto')
          if (h?.play) void transport.play('auto').catch(() => {})
        }}
        onTimeUpdate={(e) => { setTime(e.currentTarget.currentTime); const b = e.currentTarget.buffered; setBuffered(b.length ? b.end(b.length - 1) : 0) }}
        onLoadedData={() => setStarted(true)} onPlay={() => { setPlaying(true); setEnded(false); setNextDeclined(false) }} onEnded={() => setEnded(true)} onPause={() => { setPlaying(false); setUp(true); save() }}
        onVolumeChange={(e) => setVolume(e.currentTarget.volume)} onWaiting={() => setWaiting(true)} onSeeking={() => setSeeking(true)} onSeeked={() => { setSeeking(false); saveSeek() }} onPlaying={() => { setWaiting(false); setSeeking(false); setStarted(true); setRolling(true) }} onCanPlay={() => setWaiting(false)}
        onError={(e) => setFailed(mediaFailure(e.currentTarget.error))} />

      <ManifestSubtitles video={video} segments={sub?.format === 'vtt' ? sub.segments : undefined} away={away}
        onFail={() => setToast("Couldn't load the subtitles")} />
      {sub?.format === 'ass' && sub.segments && !away && (
        <Subtitles key={full ? 'full' : 'mini'} video={video} segments={sub.segments}
          onFallback={() => setToast("Couldn't draw the subtitles in the file's own look")}
          onFail={() => setToast("Couldn't load the subtitles")} />
      )}

      {/* Until the first picture: the title and a status line, so a click is answered at once. After that, only the ring, while it rebuffers or a seek loads. */}
      {!failed && (waiting || seeking || !started || intro) && (
        <div className="pl-load" role="status" aria-label="Loading">
                    <svg className="pl-ring" viewBox="0 0 48 48" aria-hidden="true" data-closing={pouring || undefined}>
            <circle className="pl-ring-track" cx="24" cy="24" r="23" pathLength="100" />
            <circle className="pl-ring-arc" cx="24" cy="24" r="23" pathLength="100"
              onTransitionEnd={(e) => { if (pouring && e.propertyName === 'stroke-dasharray') setIntro(false) }} />
          </svg>
          {full && (intro || !started) && (
            <div className="pl-load-text">
              <div className="pl-load-name">{session.sub && <span>{session.sub}</span>}<b>{session.title || 'Playing'}</b></div>
              {!started && <p className="pl-load-note">{preparing ? PREPARING_TEXT : src ? 'Buffering…' : 'Starting the stream…'}</p>}
              {started && settled && holding && <p className="pl-load-note">Getting in sync with the room…</p>}
            </div>
          )}
        </div>
      )}

      {full ? (
        <>
          <div className="pl-fade pl-top" /><div className="pl-fade pl-bottom" />

          <div className="pl-head">
            <Btn label="Back" tip onClick={stop}><BackIcon /></Btn>
            <div className="pl-name"><b>{session.title || 'Playing'}</b>{session.sub && <span>{session.sub}</span>}</div>
            {driven && lounge?.room && <MemberStrip members={lounge.members} room={lounge.room} />}
            {/* At phone width the cast button sits at the top right, on the row of Back and the title (as Plex). It is
                drawn only when a screen is found. */}
            {phone && cast.can && <Btn label={cast.airplay ? 'AirPlay' : 'Cast'} className="pl-cast" on={cast.wireless} onClick={cast.open}><CastIcon /></Btn>}
          </div>
          {driven && <PlayerLounge />}
          {solo && ended && !nextDeclined && nextUp.data && <UpNextPrompt key={nextUp.data.id} next={nextUp.data} onPlay={playNext} onCancel={() => setNextDeclined(true)} />}

          {hud && (
            <div className="kow-glass kow-glass--toast pl-hud" data-material="toast" data-done={hud.done || undefined} aria-hidden="true">
              <span className="pl-swap" data-icon={hud.off || hud.level === 0 ? 'muted' : 'volume'}><VolumeIcon /><MutedIcon /></span>
              <span className="pl-hud-bar"><i style={{ transform: `scaleX(${hud.off ? 0 : hud.level})` }} /></span>
              <b key={hud.n}>{hud.off ? 0 : Math.round(hud.level * 100)}</b>
            </div>
          )}
          {toast && <div className="kow-glass kow-glass--toast pl-toast" data-material="toast" role="status">{toast}</div>}

          <div className="pl-mid">
            <Btn disabled={hostOnly} label={`Back ${SKIP} seconds`} onClick={() => skip(-SKIP)}><span key={hop?.dir === -1 ? hop.n : 0} className="pl-hop" data-dir={hop?.dir === -1 ? -1 : undefined}><SkipBackIcon /></span></Btn>
            <Btn disabled={hostOnly} label={playing && !opening ? 'Pause' : 'Play'} onClick={toggle} className="pl-big"><span className="pl-swap" data-icon={playing && !opening ? 'pause' : 'play'}><PlayIcon /><PauseIcon /></span></Btn>
            <Btn disabled={hostOnly} label={`Forward ${SKIP} seconds`} onClick={() => skip(SKIP)}><span key={hop?.dir === 1 ? hop.n : 0} className="pl-hop" data-dir={hop?.dir === 1 ? 1 : undefined}><SkipForwardIcon /></span></Btn>
            {hop && <div className="pl-tally" data-dir={hop.dir} data-done={hop.done || undefined} aria-hidden="true"><span key={hop.n}>{hop.dir < 0 ? '−' : '+'}{hop.total}s</span></div>}
          </div>

          <div className="pl-foot" style={css}>
            <div ref={bar} className="pl-track" role="slider" tabIndex={0} aria-label="Seek" aria-disabled={hostOnly || undefined} title={hostOnly ? 'Only the host can do this' : undefined} aria-valuemin={0} aria-valuemax={Math.round(length)} aria-valuenow={Math.round(shown)}
              aria-valuetext={`${stamp(shown)} of ${stamp(length)}`}
              onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); drag(e) }} onPointerMove={(e) => { if (scrub !== undefined) drag(e) }} onPointerUp={drag}>
              <i className="pl-loaded" /><i className="pl-played" /><em />
            </div>
            <div className="pl-times"><span>{stamp(shown)}</span>{driven && <RoomClock place="player" />}<span>−{stamp(Math.max(0, length - shown))}</span></div>
            <div className="pl-tools">
              <Btn label="Minimise to a small window" onClick={minimize}><MiniPlayerIcon /></Btn>
              {/* In a Lounge Room the room owns the speed (small changes keep the devices in sync). */}
              {!(driven && lounge?.room) && <Btn label="Playback speed" onClick={() => { const s = nextSpeed(speed); setSpeed(s); v().playbackRate = s }} className="pl-text">{speed}×</Btn>}
              <div className="pl-vol">
                <Btn label={muted ? 'Unmute' : 'Mute'} onClick={() => mute()} ping={pings.mute ?? 0}><span className="pl-swap" data-icon={muted ? 'muted' : 'volume'}><VolumeIcon /><MutedIcon /></span></Btn>
                <input type="range" min={0} max={1} step={0.01} aria-label="Volume" value={muted ? 0 : volume} style={{ '--v': `${(muted ? 0 : volume) * 100}%` } as CSSProperties}
                  onChange={(e) => { const x = Number(e.target.value); v().volume = x; if (x > 0 && muted) setMuted(false) }} />
              </div>
              <span className="pl-sp" />
              <LoungeWidget variant="player" />
              {!phone && cast.can && <Btn label="Cast to a screen" on={cast.wireless} onClick={cast.open}><CastIcon /></Btn>}
              <Menu label="Video quality" triggerLabel="Video quality" triggerClassName="kow-glass kow-glass--control pl-btn" triggerMaterial="control" selection="single" container={root} allowOutsideClick focusSelectedOnKeyboardOpen onOpenChange={(o) => { menuUp.current = o; wake() }}
                items={[{ group: 'Video quality' }, ...qualities.map((q) => ({ label: q.label, checked: q.id === shownQuality, onSelect: () => pickQuality(q.id) }))]} footer={videoNote}><QualityIcon /></Menu>
              {audios.length > 1 && (
                <Menu label="Audio" triggerLabel="Audio" triggerClassName="kow-glass kow-glass--control pl-btn" triggerMaterial="control" selection="single" container={root} allowOutsideClick focusSelectedOnKeyboardOpen onOpenChange={(o) => { menuUp.current = o; wake() }}
                  items={[{ group: 'Audio' }, { label: 'Use series or account default', onSelect: useDefaultAudio }, 'separator', ...audios.map((a) => ({ label: a.label, checked: a.number === activeAudio, onSelect: () => pickAudio(a) }))]} footer={audioNote}><AudioIcon /></Menu>
              )}
              {choices.length === 0
                ? <Btn label="Subtitles" onClick={() => setToast('No subtitles for this title')}><SubtitlesIcon /></Btn>
                : <Menu label="Subtitles" triggerLabel="Subtitles" triggerClassName={`kow-glass kow-glass--control pl-btn${activeSub ? ' pl-on' : ''}`} triggerMaterial="control" selection="single" container={root} allowOutsideClick focusSelectedOnKeyboardOpen onOpenChange={(o) => { menuUp.current = o; wake() }}
                    items={[{ group: 'Subtitles' }, { label: 'Use series or account default', onSelect: useDefaultSubtitle }, 'separator', { label: 'Off', checked: activeSub === 0, onSelect: () => pickSub('off') },
                      ...choices.map((c) => ({ label: c.picture ? `${c.label} · burned in` : c.label, checked: activeSub === c.number, onSelect: () => pickSub(c) }))]}><SubtitlesIcon /></Menu>}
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

      {full && helpOpen && <Preview title="Keyboard shortcuts" container={root} onClose={() => setHelpOpen(false)}><KeyList keys={PLAYER_KEYS} /></Preview>}
      {failed && (
        <div className="pl-error" role="alert">
          <div><h2>Can't play this</h2><p>{failed.message}</p>
            {failed.details && <details className="pl-error-details"><summary>Technical details</summary><p>{failed.details}</p></details>}
            <div className="pl-actions">
              <button type="button" className="btn primary" onClick={() => { setFailed(undefined); setWaiting(true); applied.current = null; setTries((n) => n + 1) }}>Retry</button>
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
    const value = q.get('subtitle')
    const match = /^(track|burn):(\d+)$/.exec(value ?? '')
    const subtitle: SubtitlePick | undefined = value === 'off' ? { off: true } : match ? (match[1] === 'burn' ? { burn: Number(match[2]) } : { track: Number(match[2]) }) : undefined
    setSession({ id: watch.params.id, title: q.get('title') ?? '', sub: q.get('sub') ?? '', start: Number(q.get('t') ?? 0), subtitle })
  } else if (session && pathname.startsWith('/login')) {
    setSession(null) // signed out
  }
  if (stopped && !watch) setStopped(null)

  const open = (s: Session) => {
    const params = new URLSearchParams({ t: String(Math.round(s.start)), title: s.title, sub: s.sub })
    if (s.subtitle) {
      if ('off' in s.subtitle) params.set('subtitle', 'off')
      else if ('track' in s.subtitle) params.set('subtitle', `track:${s.subtitle.track}`)
      else if ('burn' in s.subtitle) params.set('subtitle', `burn:${s.subtitle.burn}`)
    }
    // From the player page (the next episode, a room's new title) the new title takes this page's place in the history:
    // Back and Esc leave the player in one step, not through every episode watched.
    return navigate(`/watch/${encodeURIComponent(s.id)}?${params}`, { replace: !!watch })
  }
  const loungeSession = useLoungeSession()
  const lounge = useLounge()
  const play: PlayFn = ({ id, title, sub = '', startMs = 0, onNavigate, subtitle }) => {
    // Opening the room's title is a join: a room the page entered by itself now drives this player.
    if (loungeSession.entered?.auto && lounge?.room && sameId(lounge.room.item_id, id)) loungeSession.claim()
    const next = { id, title, sub, start: startMs, subtitle }
    // In the corner a different title replaces the stream there; the same one opens the page.
    if (session && !watch && session.id !== id) setSession(next)
    else {
      if (session?.id === id && subtitle) setSession({ ...session, subtitle })
      onNavigate?.(); void open(next)
    }
  }

  const leave = () => { if (history.length > 1) void navigate(-1); else void navigate('/') }
  const stop = () => { if (!session) return; setSession(null); if (watch) { setStopped(session.id); leave() } }

  // A room that goes idle (its host stopped the video) closes the player of the title it had.
  const roomItem = lounge?.room ? (lounge.room.item_id === null ? null : String(lounge.room.item_id)) : undefined
  const lastRoomItem = useRef(roomItem)
  useEffect(() => {
    const prev = lastRoomItem.current
    lastRoomItem.current = roomItem
    if (roomItem === null && prev && session?.id === prev) stop()
  }, [roomItem]) // eslint-disable-line react-hooks/exhaustive-deps -- only a change of the room's title matters

  return (
    <PlayContext.Provider value={play}>
      <OpenItemContext.Provider value={session?.id ?? null}>
        <PlayLoadingContext.Provider value={loadingId}>{children}</PlayLoadingContext.Provider>
      </OpenItemContext.Provider>
      {session && (
        <Player key={session.id} session={session} full={!!watch}
          onMinimize={leave}
          onLoading={(on) => setLoadingId(on ? session.id : null)}
          onStop={stop}
          onExpand={(at) => void open({ ...session, start: at })} />
      )}
    </PlayContext.Provider>
  )
}
