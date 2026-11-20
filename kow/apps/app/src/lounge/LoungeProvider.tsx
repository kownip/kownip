// Puts the page in a room: one socket, one driver, and the lounge transport for the player.
import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react'
import { TransportContext, type TransportFactory } from '../player/transport'
import { Clock } from './clock'
import { Driver } from './driver'
import { createLoungeTransport } from './loungeTransport'
import type { ClientMsg, Member, Room } from './protocol'
import { LoungeSocket } from './socket'
import { LoungeContext, type Lounge } from './useLounge'

export interface LoungeProviderProps {
  url: string
  deviceId: string
  passOnly: boolean
  children: ReactNode
}

// Until the socket exists the player gets a transport that does nothing, never the solo one.
const idle: TransportFactory = () => ({
  play: () => Promise.resolve(),
  pause: () => {},
  seek: () => {},
  skip: () => 0,
})

export function LoungeProvider({ url, deviceId, passOnly, children }: LoungeProviderProps) {
  const [driver, setDriver] = useState<Driver | null>(null)
  const [room, setRoom] = useState<Room | null>(null)
  const [members, setMembers] = useState<Member[]>([])
  const [memberId, setMemberId] = useState<number | null>(null)
  const [drift, setDrift] = useState<number | null>(null)
  const [joinPrompt, setJoinPrompt] = useState<Lounge['joinPrompt']>(null)
  const [sharePrompt, setSharePrompt] = useState<Lounge['sharePrompt']>(null)
  const [closed, setClosed] = useState<Lounge['closed']>(null)
  const [mutedFallback, setMutedFallback] = useState(false)
  const [cannotSync, setCannotSync] = useState(false)

  useEffect(() => {
    const clock = new Clock()
    let d: Driver | null = null
    const socket = new LoungeSocket({
      url,
      clock,
      hello: () => ({ t: 'hello', device_id: deviceId, caps: { rate: false }, engine: 'hls.js' }),
      onMessage: (msg) => d?.handle(msg),
    })
    d = new Driver(socket, clock)
    d.listeners = {
      onPrompt: setDrift,
      onMutedFallback: () => setMutedFallback(true),
      onCannotSync: () => setCannotSync(true),
      onMessage: (msg) => {
        if (msg.t === 'welcome') { setMemberId(msg.member_id); setRoom(msg.room) }
        else if (msg.t === 'state') setRoom(msg.room)
        else if (msg.t === 'members') setMembers(msg.members)
        else if (msg.t === 'join_prompt') setJoinPrompt(msg.members)
        else if (msg.t === 'share_prompt') setSharePrompt(msg)
        else if (msg.t === 'removed' || msg.t === 'ended') setClosed({ kind: msg.t, reason: msg.reason })
      },
    }
    socket.connect()
    // eslint-disable-next-line react-hooks/set-state-in-effect -- the runtime exists only after mount
    setDriver(d)
    return () => {
      d?.dispose()
      socket.close()
      setDriver(null)
    }
  }, [url, deviceId])

  const send = useCallback((msg: ClientMsg) => { driver?.send(msg) }, [driver])
  const factory = useMemo(() => (driver ? createLoungeTransport(driver) : idle), [driver])
  const value = useMemo<Lounge>(() => ({
    room, members, memberId, drift, joinPrompt, sharePrompt, closed, mutedFallback, cannotSync, passOnly, send,
    answerPrompt: (a) => driver?.answerPrompt(a),
    dismissJoinPrompt: () => setJoinPrompt(null),
    dismissSharePrompt: () => setSharePrompt(null),
    userGesture: () => {
      setCannotSync(false)
      setMutedFallback(false)
      void driver?.userGesture()
    },
    reportFailure: (reason) => driver?.reportFailure(reason),
  }), [room, members, memberId, drift, joinPrompt, sharePrompt, closed, mutedFallback, cannotSync, passOnly, send, driver])

  return (
    <LoungeContext.Provider value={value}>
      <TransportContext.Provider value={factory}>{children}</TransportContext.Provider>
    </LoungeContext.Provider>
  )
}
