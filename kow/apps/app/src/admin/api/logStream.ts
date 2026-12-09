import { useEffect, useRef, useState } from 'react'
import { ApiError, readEventStream, type SseEvent, type components } from '@kow/shared'

type LiveLogEntry = components['schemas']['LiveLogEntry']

/** One line of the live log. A job's stream sends plain log entries; the queue stream adds which task wrote it. */
export interface LiveLine {
  /** Unique within one stream, for React keys. */
  n: number
  seq: number
  time: string
  level: LiveLogEntry['level']
  message: string
  fields?: Record<string, unknown>
  jobId?: string
  taskId?: string
  kind?: string
  key?: string
}

export type LogStreamStatus = 'connecting' | 'live' | 'reconnecting' | 'ended' | 'failed'

export interface LogStreamState {
  lines: LiveLine[]
  status: LogStreamStatus
  /** Older lines moss trimmed before this stream began (`event: dropped`). */
  dropped: number
  /** A job's final state, once its stream sent `event: end`. */
  endState?: string
}

export const LOG_LINE_CAP = 1000
const RETRY_MS = [1000, 2000, 5000, 10000]

/** The stream's path: one job's stored log, or the live task log, optionally narrowed to a job, task or level. */
export function logStreamPath(target: LogTarget): string {
  if (target.type === 'job') return `/api/v1/jobs/${encodeURIComponent(target.id)}/logs`
  const params = new URLSearchParams()
  if (target.type === 'job-live') params.set('job', target.id)
  if (target.type === 'task') params.set('task', target.id)
  if (target.level) params.set('level', target.level)
  const q = params.toString()
  return `/api/v1/admin/queue/logs/stream${q ? `?${q}` : ''}`
}

/** What to read: everything running (`all`), the live lines of one job (`job-live`) or task (`task`), or a job's
    stored log (`job`, which resumes by `Last-Event-ID` and ends with the job). */
export type LogTarget =
  | { type: 'all'; level?: LiveLogEntry['level'] }
  | { type: 'job-live'; id: string; level?: LiveLogEntry['level'] }
  | { type: 'task'; id: string; level?: LiveLogEntry['level'] }
  | { type: 'job'; id: string; level?: undefined }

/** Turns one `log` event into a line, or undefined when its data is not a log entry. */
export function lineOf(event: SseEvent, n: number): LiveLine | undefined {
  try {
    const v = JSON.parse(event.data) as Partial<LiveLogEntry>
    if (typeof v.message !== 'string' || typeof v.level !== 'string') return undefined
    return {
      n, seq: Number(v.seq ?? event.id ?? 0), time: String(v.time ?? ''), level: v.level, message: v.message,
      fields: v.fields, jobId: v.job_id, taskId: v.task_id, kind: v.kind, key: v.key,
    }
  } catch {
    return undefined
  }
}

/** Follows a moss event stream into a capped list of lines. A dropped connection reconnects with a growing
    pause, and a job's stream resumes after the last `seq` it saw. `event: end` finishes it for good; a refusal
    (404, 403) fails it without retrying. Pass `target: undefined` to stay disconnected. */
export function useLogStream(target: LogTarget | undefined, retryMs: readonly number[] = RETRY_MS): LogStreamState {
  const [state, setState] = useState<LogStreamState>({ lines: [], status: 'connecting', dropped: 0 })
  const path = target ? logStreamPath(target) : undefined
  const resumes = target?.type === 'job'
  const delays = useRef(retryMs)

  useEffect(() => { delays.current = retryMs }, [retryMs])

  useEffect(() => {
    if (!path) return
    const abort = new AbortController()
    let timer: ReturnType<typeof setTimeout> | undefined
    let lastId: string | undefined
    let counter = 0
    let attempt = 0
    let opened = 0

    const connect = async () => {
      let ended = false
      try {
        await readEventStream(path, {
          signal: abort.signal,
          lastEventId: resumes ? lastId : undefined,
          onOpen: () => {
            attempt = 0
            // The live task stream replays what each running task remembers on every connect, so a reconnect
            // starts the list again instead of repeating lines. A job's stream resumes by id and keeps them.
            const again = opened++ > 0 && !resumes
            setState((s) => ({ ...s, status: 'live', lines: again ? [] : s.lines }))
          },
          onEvent: (event) => {
            if (event.id) lastId = event.id
            if (event.event === 'log') {
              const line = lineOf(event, counter++)
              if (line) setState((s) => ({ ...s, lines: [...s.lines, line].slice(-LOG_LINE_CAP) }))
            } else if (event.event === 'dropped') {
              try { setState((s) => ({ ...s, dropped: Number((JSON.parse(event.data) as { dropped?: number }).dropped ?? 0) })) } catch { /* ignore */ }
            } else if (event.event === 'end') {
              ended = true
              let endState: string | undefined
              try { endState = (JSON.parse(event.data) as { state?: string }).state } catch { /* ignore */ }
              setState((s) => ({ ...s, status: 'ended', endState }))
            }
          },
        })
      } catch (error) {
        if (abort.signal.aborted) return
        if (error instanceof ApiError && error.status >= 400 && error.status < 500 && error.status !== 429) {
          setState((s) => ({ ...s, status: 'failed' }))
          return
        }
      }
      if (abort.signal.aborted || ended) return
      setState((s) => ({ ...s, status: 'reconnecting' }))
      const list = delays.current
      const wait = list[Math.min(attempt, list.length - 1)] ?? 1000
      attempt += 1
      timer = setTimeout(() => void connect(), wait)
    }
    queueMicrotask(() => {
      if (abort.signal.aborted) return
      setState({ lines: [], status: 'connecting', dropped: 0 })
      void connect()
    })
    return () => {
      abort.abort()
      if (timer) clearTimeout(timer)
    }
  }, [path, resumes])

  return state
}
