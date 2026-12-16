// The event stream socket: connect, reconnect with backoff, and stop for good when the session ended.
import { BACKOFF_MS, type WebSocketLike } from '../watch-together/socket'
import { parseFrame, type EventFrame } from './frames'

export interface EventSocketOptions {
  url: string
  /** Called just before each socket is made. Data read after this moment is covered by that socket's first `reset`. */
  onConnecting: () => void
  /** A `reset` or a `change`. */
  onFrame: (frame: Exclude<EventFrame, { t: 'error' }>) => void
  /** True from the first `reset` of a socket until it closes: only then does the stream say every change. */
  onLive: (live: boolean) => void
  /** The server ended the session. The socket does not connect again. */
  onUnauthenticated: () => void
  createSocket?: (url: string) => WebSocketLike
}

export class EventSocket {
  private ws: WebSocketLike | null = null
  private stopped = false
  private live = false
  private attempt = 0
  private retryTimer: ReturnType<typeof setTimeout> | null = null
  private readonly create: (url: string) => WebSocketLike

  constructor(private readonly opts: EventSocketOptions) {
    // WebSocket types its handlers with DOM events; WebSocketLike takes plain objects, so that the test sockets are simple.
    this.create = opts.createSocket ?? ((u) => new WebSocket(u) as unknown as WebSocketLike)
  }

  connect(): void {
    if (this.stopped) return
    this.opts.onConnecting()
    const ws = this.create(this.opts.url)
    this.ws = ws
    ws.onmessage = (ev) => {
      if (this.ws !== ws || typeof ev.data !== 'string') return
      const frame = parseFrame(ev.data)
      if (!frame) return
      if (frame.t === 'error') {
        this.stop()
        this.opts.onUnauthenticated()
        return
      }
      if (frame.t === 'reset') {
        this.attempt = 0
        this.setLive(true)
      }
      this.opts.onFrame(frame)
    }
    ws.onclose = () => {
      if (this.ws !== ws) return
      this.ws = null
      this.setLive(false)
      this.scheduleReconnect()
    }
    ws.onopen = () => {}
    ws.onerror = () => {}
  }

  /** Close the socket and do not connect again (sign-out, or the session ended). */
  stop(): void {
    this.stopped = true
    if (this.retryTimer) clearTimeout(this.retryTimer)
    this.retryTimer = null
    const ws = this.ws
    this.ws = null
    ws?.close()
    this.setLive(false)
  }

  private setLive(live: boolean): void {
    if (this.live === live) return
    this.live = live
    this.opts.onLive(live)
  }

  private scheduleReconnect(): void {
    if (this.stopped) return
    const wait = BACKOFF_MS[Math.min(this.attempt, BACKOFF_MS.length - 1)]
    this.attempt += 1
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null
      this.connect()
    }, wait)
  }
}
