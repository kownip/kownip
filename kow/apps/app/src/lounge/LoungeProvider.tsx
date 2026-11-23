// Puts the page in a room: one socket, one driver, and the lounge transport for the player.
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { playbackEngine } from '../player/engine'
import { TransportContext, createLocalTransport, type TransportFactory } from '../player/transport'
import { Clock, now } from './clock'
import { Driver } from './driver'
import { resolveJoinPrompt } from './roster'
import { createLoungeTransport } from './loungeTransport'
import { helloFrame, type ClientMsg, type Id, type Member, type Room } from './protocol'
import { LoungeSocket } from './socket'
import { LoungeContext, type Lounge } from './useLounge'

export interface LoungeProviderProps {
  /** The room's socket address. Null means no room: the page plays on its own. */
  url: string | null
  deviceId: string
  /** Leave out to follow this member's own access; true plays on a room pass (no progress is saved). */
  passOnly?: boolean
  children: ReactNode
}

// Until the socket exists the player gets a transport that does nothing, never the solo one.
const idle: TransportFactory = () => ({
  play: () => Promise.resolve(),
  pause: () => {},
  seek: () => {},
  skip: () => 0,
})

export function LoungeProvider({ url, deviceId, passOnly: passOnlyProp, children }: LoungeProviderProps) {
  const [driver, setDriver] = useState<Driver | null>(null)
  const [room, setRoom] = useState<Room | null>(null)
  const [members, setMembers] = useState<Member[]>([])
  const [memberId, setMemberId] = useState<Id | null>(null)
  const [drift, setDrift] = useState<number | null>(null)
  const [joinIds, setJoinIds] = useState<Id[]>([])
  const [sharePrompt, setSharePrompt] = useState<Lounge['sharePrompt']>(null)
  const [closed, setClosed] = useState<Lounge['closed']>(null)
  const [mutedFallback, setMutedFallback] = useState(false)
  const [cannotSync, setCannotSync] = useState(false)
  const [connected, setConnected] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [pending, setPending] = useState(false)
  const [problem, setProblem] = useState<Lounge['problem']>(null)
  const joined = useRef(false)

  useEffect(() => {
    if (!url) return
    const clock = new Clock()
    joined.current = false
    let d: Driver | null = null
    const socket: LoungeSocket = new LoungeSocket({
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
      onMessage: (msg) => {
        if (msg.t === 'welcome') { joined.current = true; setPending(false); setMemberId(msg.member_id); setRoom(msg.room) }
        else if (msg.t === 'state') setRoom(msg.room)
        else if (msg.t === 'members') setMembers(msg.members)
        else if (msg.t === 'join_prompt') setJoinIds(msg.members)
        else if (msg.t === 'share_prompt') setSharePrompt(msg)
        else if (msg.t === 'pending') setPending(true)
        else if (msg.t === 'error') {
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
    // eslint-disable-next-line react-hooks/set-state-in-effect -- the runtime exists only after mount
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
      setConnected(false)
      setError(null)
      setPending(false)
      setProblem(null)
    }
  }, [url, deviceId])

  const send = useCallback((msg: ClientMsg) => { driver?.send(msg) }, [driver])
  const factory = useMemo(() => (driver ? createLoungeTransport(driver) : idle), [driver])
  const joinPrompt = useMemo(() => resolveJoinPrompt(joinIds, members), [joinIds, members])
  const passOnly = passOnlyProp ?? members.find((m) => m.id === memberId)?.own_access === false
  const value = useMemo<Lounge | null>(() => (!url ? null : {
    room, members, memberId, drift, joinPrompt, sharePrompt, closed, mutedFallback, cannotSync, passOnly, connected, error, problem, pending, send,
    answerPrompt: (a) => driver?.answerPrompt(a),
    dismissJoinPrompt: () => setJoinIds([]),
    dismissSharePrompt: () => setSharePrompt(null),
    userGesture: () => {
      setCannotSync(false)
      setMutedFallback(false)
      void driver?.userGesture()
    },
    reportFailure: (reason) => driver?.reportFailure(reason),
    serverNow: () => driver?.serverNow() ?? now(),
  }), [url, room, members, memberId, drift, joinPrompt, sharePrompt, closed, mutedFallback, cannotSync, passOnly, connected, error, problem, pending, send, driver])

  return (
    <LoungeContext.Provider value={value}>
      <TransportContext.Provider value={url ? factory : createLocalTransport}>{children}</TransportContext.Provider>
    </LoungeContext.Provider>
  )
}
