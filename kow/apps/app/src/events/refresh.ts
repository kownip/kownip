// What a frame of the event stream makes old, and when it is read again.
import type { Query, QueryClient, QueryKey } from '@tanstack/react-query'
import { jobKeys, jobsKeys, jobTaskKeys, taskKeys } from '@kow/shared'
import { myRequestsQuery } from '../queries/requests'
import type { ChangeKind } from './frames'

/** The shortest time between two refetches of the queries of one kind. A busy scan changes each job about once a second. */
export const THROTTLE_MS = 2_000

/** The kind whose changes make the answer under `key` old, and its row (`id`); no `id`: any change of the kind. Null: the
    stream does not cover the answer, so its page keeps polling. Grab and request keys are the portal's (`acquisitionKeys`),
    which the viewer cannot import; a test keeps them equal. */
export function coveredBy(key: QueryKey): { kind: ChangeKind; id?: string } | null {
  const [head, a, b] = key
  const row = (kind: ChangeKind, id: unknown) => (typeof id === 'string' ? { kind, id } : null)
  switch (head) {
    case jobsKeys.all[0]: return { kind: 'job' }
    case jobKeys.all[0]: return row('job', a)
    case jobTaskKeys.all[0]: return row('job', a)
    // A task's changes come as changes of its job, and its key does not name the job.
    case taskKeys.all[0]: return { kind: 'job' }
    case 'grabs': return a === 'one' ? row('grab', b) : { kind: 'grab' }
    case 'download-queue': return { kind: 'grab' }
    case 'download-history': return { kind: 'grab' }
    case 'title-requests': return a === 'one' ? row('request', b) : { kind: 'request' }
    case myRequestsQuery().queryKey[0]: return { kind: 'request' }
    default: return null
  }
}

/** What one kind owes. Fetches are counted in the order they start; an answer whose fetch started after a frame came is
    newer than the change that frame tells of, so it is not read again. */
interface Owed {
  /** A change came: every list of the kind, and the rows in `ids`, fetched at or before `seq`. */
  lists: boolean
  ids: Set<string>
  seq: number
  /** A `reset`: every answer of the kind fetched at or before this count. */
  resetBefore: number | null
}

/** Turns frames into query invalidations on `client`, at most once per `THROTTLE_MS` for all kinds together. A query that
    is fetching is not canceled: it is read again once that fetch ended, at the next turn. */
export class StreamRefresher {
  private count = 0
  private readonly started = new WeakMap<Query, number>()
  private connectedAt = 0
  private owed = new Map<ChangeKind, Owed>()
  private lastFlush = -Infinity
  private timer: ReturnType<typeof setTimeout> | null = null
  private readonly unsubscribe: () => void

  /** `kinds`: the kinds this user hears (a user who is not an administrator hears only `request`). */
  constructor(private readonly client: QueryClient, private readonly kinds: readonly ChangeKind[], private readonly now = () => Date.now()) {
    this.unsubscribe = client.getQueryCache().subscribe((event) => {
      if (event.type === 'updated' && event.action.type === 'fetch') this.started.set(event.query, ++this.count)
    })
  }

  /** A socket is about to open. Its `reset {connected}` covers what was fetched before now. */
  connecting(): void {
    this.connectedAt = this.count
  }

  reset(reason: 'connected' | 'overflow'): void {
    // After an overflow, changes were lost at any time since the socket opened: everything fetched until now is old.
    const before = reason === 'connected' ? this.connectedAt : this.count
    for (const kind of this.kinds) {
      const owed = this.owedFor(kind)
      owed.resetBefore = Math.max(owed.resetBefore ?? 0, before)
    }
    this.schedule()
  }

  change(kind: ChangeKind, ids: readonly string[]): void {
    if (!this.kinds.includes(kind)) return
    const owed = this.owedFor(kind)
    owed.lists = true
    for (const id of ids) owed.ids.add(id)
    owed.seq = this.count
    this.schedule()
  }

  stop(): void {
    if (this.timer) clearTimeout(this.timer)
    this.timer = null
    this.owed.clear()
    this.unsubscribe()
  }

  private owedFor(kind: ChangeKind): Owed {
    let owed = this.owed.get(kind)
    if (!owed) {
      owed = { lists: false, ids: new Set(), seq: 0, resetBefore: null }
      this.owed.set(kind, owed)
    }
    return owed
  }

  private schedule(): void {
    if (this.timer) return
    const wait = this.lastFlush + THROTTLE_MS - this.now()
    if (wait <= 0) this.flush()
    else this.timer = setTimeout(() => this.flush(), wait)
  }

  private isOld(query: Query): boolean {
    const covered = coveredBy(query.queryKey)
    const owed = covered && this.owed.get(covered.kind)
    if (!covered || !owed) return false
    const fetched = this.started.get(query) ?? 0
    if (owed.resetBefore !== null && fetched <= owed.resetBefore) return true
    const named = covered.id === undefined ? owed.lists : owed.ids.has(covered.id)
    return named && fetched <= owed.seq
  }

  private flush(): void {
    this.timer = null
    this.lastFlush = this.now()
    let busy = false
    void this.client.invalidateQueries({
      predicate: (query) => {
        if (!this.isOld(query)) return false
        if (query.state.fetchStatus !== 'fetching') return true
        busy = true
        return false
      },
    })
    // Each query that was read again now has a later fetch, so keeping what is owed reads only the busy ones next time.
    if (busy) this.schedule()
    else this.owed.clear()
  }
}
