import { getConfig } from '../config'
import { ApiError } from './request'

/** One server-sent event: its `event:` name (`message` when it names none), the joined `data:` lines and its `id:`. */
export interface SseEvent {
  event: string
  data: string
  id?: string
}

/** An incremental parser for a text/event-stream body. Push chunks as they arrive (they may split anywhere, even
    inside a line or a CRLF pair); every complete event comes back. Comment lines (`: keepalive`) are dropped. */
export class SseParser {
  private buffer = ''
  private event = ''
  private data: string[] = []
  private id: string | undefined
  private hasData = false

  push(chunk: string): SseEvent[] {
    this.buffer += chunk
    const out: SseEvent[] = []
    // A line ends at \n, \r\n or a lone \r. A trailing \r may be half of \r\n, so it waits for the next chunk.
    for (;;) {
      const m = /\r\n|\n|\r(?!$)/.exec(this.buffer)
      if (!m) break
      const line = this.buffer.slice(0, m.index)
      this.buffer = this.buffer.slice(m.index + m[0].length)
      const done = this.line(line)
      if (done) out.push(done)
    }
    return out
  }

  private line(line: string): SseEvent | undefined {
    if (line === '') {
      if (!this.hasData && !this.event) return undefined
      const event: SseEvent = { event: this.event || 'message', data: this.data.join('\n'), id: this.id }
      this.event = ''
      this.data = []
      this.hasData = false
      return event
    }
    if (line.startsWith(':')) return undefined
    const colon = line.indexOf(':')
    const field = colon === -1 ? line : line.slice(0, colon)
    let value = colon === -1 ? '' : line.slice(colon + 1)
    if (value.startsWith(' ')) value = value.slice(1)
    if (field === 'event') this.event = value
    else if (field === 'data') { this.data.push(value); this.hasData = true }
    else if (field === 'id' && !value.includes('\0')) this.id = value
    return undefined
  }
}

export interface EventStreamOptions {
  signal: AbortSignal
  /** Sent as `Last-Event-ID`, so a reconnect resumes after the last event seen. */
  lastEventId?: string
  onOpen?: () => void
  onEvent: (event: SseEvent) => void
}

/** Reads a moss event stream until it ends or `signal` aborts. Resolves when the server closes the stream (the
    caller decides whether to reconnect) and rejects on a refusal (`ApiError`) or a network failure. */
export async function readEventStream(path: string, options: EventStreamOptions): Promise<void> {
  const res = await fetch(`${getConfig().apiBase}${path}`, {
    headers: {
      Accept: 'text/event-stream',
      ...(options.lastEventId ? { 'Last-Event-ID': options.lastEventId } : {}),
    },
    signal: options.signal,
  })
  if (!res.ok) {
    let code = 'unknown'
    let message = res.statusText
    try {
      const body = (await res.json()) as { error?: { code?: string; message?: string } }
      code = body.error?.code ?? code
      message = body.error?.message ?? message
    } catch {
      // not a JSON error body
    }
    throw new ApiError(res.status, code, message)
  }
  if (!res.body) return
  options.onOpen?.()
  const parser = new SseParser()
  const decoder = new TextDecoder()
  const reader = res.body.getReader()
  for (;;) {
    const { done, value } = await reader.read()
    if (done) break
    for (const event of parser.push(decoder.decode(value, { stream: true }))) options.onEvent(event)
  }
}
