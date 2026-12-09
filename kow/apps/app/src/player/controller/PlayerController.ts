// The one owner of the player's video element: the engine, the media events, the commands and the saved progress.
// React reads it with useSyncExternalStore and calls its methods. Every timer and listener it starts ends in dispose().
import { attachPlayback } from '../engine'
import { mediaFailure, type PlaybackFailure } from '../mediaError'
import { createLocalTransport, type Origin, type Transport } from '../transport'

const SAVE_EVERY = 10 // seconds of played time between two saves
const SEEK_SAVE_MS = 400 // a seek is saved once no other follows it for this long (a held arrow key, a drag)
const MAX_STEP = 5 // seconds; a larger move between two timeupdates is not play

export type Phase = 'idle' | 'loading' | 'playing' | 'paused' | 'ended'

export interface PlayerState {
  readonly phase: Phase
  /** The video's own `play` came, and no `pause` since. */
  readonly playing: boolean
  readonly waiting: boolean
  /** A seek is under way. */
  readonly seeking: boolean
  /** The first picture has arrived. */
  readonly started: boolean
  /** The number of `playing` events: the picture moved. */
  readonly rolls: number
  readonly ended: boolean
  /** The viewer turned the next episode down; the next play clears it. */
  readonly nextDeclined: boolean
  readonly volume: number
  readonly muted: boolean
  readonly failed: PlaybackFailure | undefined
}

export interface Timeline {
  readonly time: number
  readonly length: number
  /** The end of the last buffered range. */
  readonly buffered: number
}

export interface PlayerOptions {
  /** Where the stream starts, in ms. */
  startMs: number
  /** Saves the position. Called only with a known duration. */
  save(positionMs: number, durationMs: number): void
}

const MEDIA_EVENTS = ['loadedmetadata', 'timeupdate', 'loadeddata', 'play', 'pause', 'ended', 'volumechange', 'waiting', 'seeking', 'seeked', 'playing', 'canplay', 'error'] as const

const phaseOf = (s: Omit<PlayerState, 'phase'>, src: string | undefined): Phase =>
  !src ? 'idle' : !s.started ? 'loading' : s.ended ? 'ended' : s.playing ? 'playing' : 'paused'

export class PlayerController implements EventListenerObject {
  private el: HTMLVideoElement | null = null
  private state: PlayerState = { phase: 'idle', playing: false, waiting: true, seeking: false, started: false, rolls: 0, ended: false, nextDeclined: false, volume: 1, muted: false, failed: undefined }
  private line: Timeline = { time: 0, length: 0, buffered: 0 }
  private readonly listeners = new Set<() => void>()
  private off: AbortController | null = null
  private src: string | undefined
  private detachEngine: (() => void) | null = null
  private transport: Transport = createLocalTransport(() => this.el)
  private handoff: { at: number; play: boolean } | null = null
  private resumeAfterHold = true
  private saving = true
  private seekSave: ReturnType<typeof setTimeout> | undefined
  private played = 0 // seconds played since the last save
  private lastTime: number | undefined

  constructor(private readonly options: PlayerOptions) {}

  // Reading

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => { this.listeners.delete(listener) }
  }

  /** A stable object: a new one only when a value changes. */
  readonly snapshot = (): PlayerState => this.state

  /** The position, apart from the state: it changes at every timeupdate. */
  readonly timeline = (): Timeline => this.line

  get paused(): boolean { return this.el?.paused ?? true }

  private set(patch: Partial<PlayerState>): void {
    const next = { ...this.state, ...patch }
    next.phase = phaseOf(next, this.src)
    if ((Object.keys(next) as (keyof PlayerState)[]).every((k) => next[k] === this.state[k])) return
    this.state = next
    this.emit()
  }

  private setLine(patch: Partial<Timeline>): void {
    const next = { ...this.line, ...patch }
    if (next.time === this.line.time && next.length === this.line.length && next.buffered === this.line.buffered) return
    this.line = next
    this.emit()
  }

  private emit(): void {
    for (const l of this.listeners) l()
  }

  // The element

  /** Binds the element and starts listening. Called again after dispose() (React's strict mode mounts twice). */
  start(el: HTMLVideoElement): void {
    this.dispose()
    this.el = el
    this.off = new AbortController()
    const { signal } = this.off
    for (const t of MEDIA_EVENTS) el.addEventListener(t, this, { signal })
    // A phone can drop a hidden page without another event, so hiding it counts as leaving.
    document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') this.save() }, { signal })
    window.addEventListener('pagehide', () => this.save(), { signal })
    el.muted = this.state.muted
    if (this.src) this.attach(this.src)
  }

  /** Ends every listener and timer and drops the stream. */
  dispose(): void {
    this.off?.abort()
    this.off = null
    clearTimeout(this.seekSave)
    this.seekSave = undefined
    this.detachEngine?.()
    this.detachEngine = null
    this.el = null
  }

  handleEvent(e: Event): void {
    const el = this.el
    if (!el) return
    switch (e.type) {
      case 'loadedmetadata': {
        this.setLine({ length: el.duration })
        const h = this.handoff
        this.handoff = null
        const at = h ? h.at : this.options.startMs / 1000
        if (at > 0) this.seek(at, 'auto')
        if (h?.play) void this.play('auto').catch(() => {})
        break
      }
      case 'timeupdate': {
        const t = el.currentTime
        const b = el.buffered
        this.setLine({ time: t, buffered: b.length ? b.end(b.length - 1) : 0 })
        if (!el.paused && !el.seeking && this.lastTime !== undefined) {
          const step = t - this.lastTime
          if (step > 0 && step < MAX_STEP) this.played += step
        }
        this.lastTime = t
        if (this.played >= SAVE_EVERY) this.save()
        break
      }
      case 'loadeddata': this.set({ started: true }); break
      case 'play': this.lastTime = el.currentTime; this.set({ playing: true, ended: false, nextDeclined: false }); break
      case 'pause': this.set({ playing: false }); this.save(); break
      case 'ended': this.set({ ended: true }); break
      case 'volumechange': this.set({ volume: el.volume }); break
      case 'waiting': this.set({ waiting: true }); break
      case 'seeking': this.lastTime = undefined; this.set({ seeking: true }); break
      case 'seeked':
        this.lastTime = el.currentTime
        this.set({ seeking: false })
        clearTimeout(this.seekSave)
        this.seekSave = setTimeout(() => this.save(), SEEK_SAVE_MS)
        break
      case 'playing': this.set({ waiting: false, seeking: false, started: true, rolls: this.state.rolls + 1 }); break
      case 'canplay': this.set({ waiting: false }); break
      case 'error': this.set({ failed: mediaFailure(el.error) }); break
    }
  }

  // The stream

  /** Plays `src`. `keepPlace`: a new stream of the same title, which goes on where the old one was. */
  load(src: string, keepPlace: boolean): void {
    const el = this.el
    if (keepPlace && el) this.handoff = { at: el.currentTime, play: !el.paused }
    this.src = src
    this.set({ failed: undefined })
    if (el) this.attach(src)
  }

  private attach(src: string): void {
    this.detachEngine?.()
    this.detachEngine = attachPlayback(this.el!, src, (failed) => this.set({ failed }))
  }

  fail(failed: PlaybackFailure): void {
    this.set({ failed })
  }

  /** After a failure: the next stream shows the ring until it plays. */
  retry(): void {
    this.set({ failed: undefined, waiting: true })
  }

  // Commands

  setTransport(transport: Transport): void {
    this.transport = transport
  }

  play(origin: Origin): Promise<void> {
    return this.transport.play(origin)
  }

  pause(origin: Origin): void {
    this.transport.pause(origin)
  }

  /** A pause while the picture loads: a new stream that is still loading must not start either. */
  pauseLoading(): void {
    this.transport.pause('user')
    if (this.handoff) this.handoff.play = false
  }

  toggle(): void {
    if (this.paused) void this.play('user')
    else this.pause('user')
  }

  seek(seconds: number, origin: Origin): void {
    this.transport.seek(seconds, origin)
    // The bar follows the time, which moves only at the next timeupdate: it stays where the viewer put it.
    if (origin === 'user') this.setLine({ time: seconds })
  }

  skip(by: number): void {
    this.setLine({ time: this.transport.skip(by, 'user') })
  }

  /** Holds the picture behind the loading screen, and remembers whether it was playing. */
  hold(): void {
    const el = this.el
    if (!el) return
    if (el.readyState > 0) this.resumeAfterHold = !el.paused
    this.pause('auto')
  }

  /** True when the end of the hold plays the picture again. */
  get resumes(): boolean { return this.resumeAfterHold }

  /** Ends the hold. Calls `held` when the play resolves but the picture stays paused (a paused room decides). A browser
      that will not start the sound unasked starts the picture muted. */
  resume(held: () => void): void {
    const el = this.el
    if (!el || !el.paused || !this.resumeAfterHold) return
    this.play('auto').then(() => { if (el.paused) held() }, () => {
      this.setMuted(true)
      void this.play('auto').catch(() => {})
    })
  }

  setMuted(muted: boolean): void {
    if (this.el) this.el.muted = muted
    this.set({ muted })
  }

  setVolume(volume: number): void {
    if (this.el) this.el.volume = Math.min(1, Math.max(0, volume))
  }

  get volume(): number { return this.el?.volume ?? 1 }

  setRate(rate: number): void {
    if (this.el) this.el.playbackRate = rate
  }

  declineNext(): void {
    this.set({ nextDeclined: true })
  }

  // Progress

  /** A member on a room pass saves nothing. */
  setSaving(on: boolean): void {
    this.saving = on
  }

  /** Saves the position now. Position 0 counts only after a seek to it: a stream that has not started is at 0 too. */
  save(): void {
    const el = this.el
    const sought = this.seekSave !== undefined
    clearTimeout(this.seekSave)
    this.seekSave = undefined
    this.played = 0
    if (!el || !this.saving || !el.duration || (!el.currentTime && !sought)) return
    this.options.save(Math.round(el.currentTime * 1000), Math.round(el.duration * 1000))
  }
}
