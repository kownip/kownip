// Puts the page in a room: one socket, one driver, and the Watch Together transport for the player.
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { playbackEngine } from '../player/engine'
import { SyncContext, type RoomSync } from '../player/transport'
import { Clock, now } from './clock'
import { Driver } from './driver'
import { resolveJoinPrompt, sameId } from './roster'
import { helloFrame, type ClientMsg, type Id, type Member, type Room } from './protocol'
import { WatchTogetherSocket } from './socket'
import { WatchTogetherContext, type WatchTogether } from './useWatchTogether'

export interface WatchTogetherProviderProps {
  /** The room's socket address. Null means no room: the page plays on its own. */
  url: string | null
  deviceId: string
  /** Leave out to follow this member's own access; true plays on a room pass (no progress is saved). */
  passOnly?: boolean
  /** moss says the session ended: leave the room at once, without a farewell. */
  onUnauthenticated?: () => void
  children: ReactNode
}

// Until the socket exists the player gets a room that does nothing, never the solo player.
const idle: RoomSync = {
  attach: () => {},
  userPlay: () => Promise.resolve(),
  userPause: () => {},
  userSeek: () => {},
  userSkip: () => 0,
}

export function WatchTogetherProvider({ url, deviceId, passOnly: passOnlyProp, onUnauthenticated, children }: WatchTogetherProviderProps) {
  const [driver, setDriver] = useState<Driver | null>(null)
  const [room, setRoom] = useState<Room | null>(null)
  const [members, setMembers] = useState<Member[]>([])
  const [memberId, setMemberId] = useState<Id | null>(null)
  const [drift, setDrift] = useState<number | null>(null)
  const [joinIds, setJoinIds] = useState<Id[]>([])
  const [sharePrompt, setSharePrompt] = useState<WatchTogether['sharePrompt']>(null)
  const [closed, setClosed] = useState<WatchTogether['closed']>(null)
  const [mutedFallback, setMutedFallback] = useState(false)
  const [cannotSync, setCannotSync] = useState(false)
  const [inPlace, setInPlace] = useState(false)
  const [connected, setConnected] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [pending, setPending] = useState(false)
  const [problem, setProblem] = useState<WatchTogether['problem']>(null)
  const [stoppedBy, setStoppedBy] = useState<string | null>(null)
  const joined = useRef(false)
  const unauthenticated = useRef(onUnauthenticated)
  useEffect(() => { unauthenticated.current = onUnauthenticated })

  useEffect(() => {
    if (!url) return
    const clock = new Clock()
    joined.current = false
    let d: Driver | null = null
    // The last room, members and member id seen, to name who cleared the title.
    let last: { room: Room | null; members: Member[]; me: Id | null } = { room: null, members: [], me: null }
    const seeRoom = (next: Room) => {
      if (next.item_id !== null) setStoppedBy(null)
      else if (last.room && last.room.item_id !== null && next.changed_by !== undefined && !sameId(next.changed_by, last.me)) {
        setStoppedBy(last.members.find((m) => sameId(m.id, next.changed_by))?.name ?? null)
      }
      last = { ...last, room: next }
      setRoom(next)
    }
    const socket: WatchTogetherSocket = new WatchTogetherSocket({
      url,
      clock,
      hello: () => helloFrame(deviceId, playbackEngine()),
      onStatus: setConnected,
      onMessage: (msg) => {
        d?.handle(msg)
      },
    })
    d = new Driver(socket, clock)
    d.listeners = {
      onPrompt: setDrift,
      onMutedFallback: () => setMutedFallback(true),
      onCannotSync: () => setCannotSync(true),
      onInPlace: setInPlace,
      onMessage: (msg) => {
        if (msg.t === 'welcome') { joined.current = true; setPending(false); setMemberId(msg.member_id); last = { ...last, me: msg.member_id }; seeRoom(msg.room) }
        else if (msg.t === 'state') seeRoom(msg.room)
        else if (msg.t === 'members') { last = { ...last, members: msg.members }; setMembers(msg.members) }
        else if (msg.t === 'join_prompt') setJoinIds(msg.members)
        else if (msg.t === 'share_prompt') setSharePrompt(msg)
        else if (msg.t === 'pending') setPending(true)
        else if (msg.t === 'error' && msg.code === 'unauthenticated') {
          socket.close()
          unauthenticated.current?.()
        } else if (msg.t === 'error') {
          // An error before the welcome is a refused join: moss closes the socket, so stop the retries too.
          if (!joined.current) { setPending(false); setError(msg.code); socket.close() }
          else setProblem((p) => ({ code: msg.code, n: (p?.n ?? 0) + 1 }))
        } else if (msg.t === 'removed' || msg.t === 'ended') {
          setClosed({ kind: msg.t, reason: msg.reason })
          socket.close()
        }
      },
    }
    socket.connect()
    // eslint-disable-next-line react-hooks/set-state-in-effect -- a driver starts timers and listeners when it is made, so only an effect, which disposes of it, can make it
    setDriver(d)
    return () => {
      d?.dispose()
      socket.close()
      setDriver(null)
      setRoom(null)
      setMembers([])
      setMemberId(null)
      setDrift(null)
      setJoinIds([])
      setSharePrompt(null)
      setClosed(null)
      setMutedFallback(false)
      setCannotSync(false)
      setInPlace(false)
      setConnected(false)
      setError(null)
      setPending(false)
      setProblem(null)
      setStoppedBy(null)
    }
  }, [url, deviceId])

  const send = useCallback((msg: ClientMsg) => { driver?.send(msg) }, [driver])
  const joinPrompt = useMemo(() => resolveJoinPrompt(joinIds, members), [joinIds, members])
  const passOnly = passOnlyProp ?? members.find((m) => m.id === memberId)?.own_access === false
  const value = useMemo<WatchTogether | null>(() => (!url ? null : {
    room, members, memberId, drift, joinPrompt, sharePrompt, closed, mutedFallback, cannotSync, inPlace, passOnly, connected, error, problem, pending, stoppedBy, send,
    answerPrompt: (a) => driver?.answerPrompt(a),
    syncSample: () => driver?.syncSample() ?? null,
    dismissJoinPrompt: () => setJoinIds([]),
    dismissSharePrompt: () => setSharePrompt(null),
    userGesture: () => {
      setCannotSync(false)
      setMutedFallback(false)
      void driver?.userGesture()
    },
    reportFailure: (reason) => driver?.reportFailure(reason),
    serverNow: () => driver?.serverNow() ?? now(),
  }), [url, room, members, memberId, drift, joinPrompt, sharePrompt, closed, mutedFallback, cannotSync, inPlace, passOnly, connected, error, problem, pending, stoppedBy, send, driver])

  return (
    <WatchTogetherContext.Provider value={value}>
      <SyncContext.Provider value={url ? (driver ?? idle) : null}>{children}</SyncContext.Provider>
    </WatchTogetherContext.Provider>
  )
}
