// One event stream socket per tab while someone is signed in. Its frames make the queries it covers old, and pages ask
// `useStreamLive` whether they can stop polling.
import { useQueryClient } from '@tanstack/react-query'
import { createContext, useContext, useLayoutEffect, useState, useSyncExternalStore, type ReactNode } from 'react'
import { useAuth } from '@kow/shared'
import type { WebSocketLike } from '../lounge/socket'
import { eventsSocketUrl } from '../queries/sockets'
import { CHANGE_KINDS, hearsKind, type ChangeKind } from './frames'
import { StreamRefresher } from './refresh'
import { EventSocket } from './socket'

type Status = { live: boolean; isAdmin: boolean }

class StatusStore {
  private status: Status = { live: false, isAdmin: false }
  private readonly listeners = new Set<() => void>()
  get = (): Status => this.status
  set(status: Status): void {
    if (status.live === this.status.live && status.isAdmin === this.status.isAdmin) return
    this.status = status
    this.listeners.forEach((fn) => fn())
  }
  subscribe = (fn: () => void): (() => void) => {
    this.listeners.add(fn)
    return () => { this.listeners.delete(fn) }
  }
}

const StreamContext = createContext<StatusStore | null>(null)

export function EventStreamProvider({ children, createSocket }: { children: ReactNode; createSocket?: (url: string) => WebSocketLike }) {
  const { state, clearSession } = useAuth()
  const client = useQueryClient()
  const [store] = useState(() => new StatusStore())
  const userId = state.status === 'signedIn' ? state.user.id : null
  const isAdmin = state.status === 'signedIn' && state.user.is_admin

  // A layout effect runs before the pages' passive effects, where their queries start to fetch. So the socket is
  // asked for first, and its first `reset` does not read those answers again.
  useLayoutEffect(() => {
    if (userId === null) return
    const refresher = new StreamRefresher(client, CHANGE_KINDS.filter((kind) => hearsKind(kind, isAdmin)))
    const socket = new EventSocket({
      url: eventsSocketUrl(),
      onConnecting: () => refresher.connecting(),
      onFrame: (frame) => (frame.t === 'reset' ? refresher.reset(frame.reason) : refresher.change(frame.kind, frame.ids)),
      onLive: (live) => store.set({ live, isAdmin }),
      onUnauthenticated: clearSession,
      createSocket,
    })
    socket.connect()
    return () => {
      socket.stop()
      refresher.stop()
    }
  }, [userId, isAdmin, client, store, clearSession, createSocket])

  return <StreamContext.Provider value={store}>{children}</StreamContext.Provider>
}

const never = () => () => {}

/** True while the event stream tells this user every change of `kind`: a page then refetches on a change and does not
    poll. False without a stream (a component test), before its first `reset`, while it reconnects, and for a kind this
    user does not hear. */
export function useStreamLive(kind: ChangeKind): boolean {
  const store = useContext(StreamContext)
  return useSyncExternalStore(store?.subscribe ?? never, () => {
    const status = store?.get()
    return !!status?.live && hearsKind(kind, status.isAdmin)
  })
}
