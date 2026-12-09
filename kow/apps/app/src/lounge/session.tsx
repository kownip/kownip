// Which room this page is in. The socket opens when a room is entered and closes when it is left.
import { useQueryClient } from '@tanstack/react-query'
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'
import { useAuth } from '@kow/shared'
import { LOUNGE_KEYS, loungeSocketUrl, useCurrentLounge, useRefreshLounges } from '../queries/lounges'
import { deviceId } from './deviceId'
import { useLoungeEnabled } from './enabled'
import { LoungeProvider } from './LoungeProvider'
import { useLounge } from './useLounge'

export interface Entered {
  id: string
  /** The join code, for a room that is closed or hidden and not yet joined. */
  code?: string
  /** Entered by itself: the page loaded (or the user signed in) as a member of the room. The device connects as not
      watching, and the room's title does not open a player by itself. */
  auto?: boolean
}

export interface LoungeSession {
  entered: Entered | null
  /** Open the room's socket. */
  enter(room: Entered): void
  /** The person opened the room's player (Join, Open player, a Play): a room entered by itself now drives this
      device's player. */
  claim(): void
  /** Close it: the page plays on its own again. Send `leave` first to give the membership up. */
  exit(): void
  /** What to tell the person after the room ended or removed them; null when nothing. */
  farewell: string | null
  clearFarewell(): void
}

/** Without a LoungeRoot (a bare component in a test) there is no room and entering does nothing. */
const none: LoungeSession = { entered: null, enter: () => {}, claim: () => {}, exit: () => {}, farewell: null, clearFarewell: () => {} }

export const SessionContext = createContext<LoungeSession>(none)

export const useLoungeSession = (): LoungeSession => useContext(SessionContext)

/** Keeps the page's room, above the player so the stream outlives the page. Wrap `PlayerProvider` in it.
    While this user has Lounge Rooms off (enabled.ts) there is no room: the socket stays closed, moss is not asked for
    the user's room, and the session is `none`. The provider stays mounted with no address, so turning the feature on
    or off does not mount the page again. */
export function LoungeRoot({ children }: { children: ReactNode }) {
  const { state } = useAuth()
  const userId = state.status === 'signedIn' ? String(state.user.id) : null
  const on = useLoungeEnabled()
  // The room and the farewell belong to the user who made them. Another user (or nobody) sees none of it, in the
  // same render: a room never outlives its person, even if moss does not close the socket.
  // `left`: the room this user left or that ended. It is not entered again by itself; another room is.
  const [own, setOwn] = useState<{ owner: string | null; entered: Entered | null; farewell: string | null; left?: string }>({ owner: userId, entered: null, farewell: null })
  const mine = own.owner === userId
  const entered = mine ? own.entered : null
  const farewell = mine ? own.farewell : null
  const queries = useQueryClient()
  useEffect(() => {
    if (own.owner === userId) return
    // eslint-disable-next-line react-hooks/set-state-in-effect -- the owner changed: drop the old user's room state
    setOwn({ owner: userId, entered: null, farewell: null })
    queries.removeQueries({ queryKey: LOUNGE_KEYS.list })
    queries.removeQueries({ queryKey: LOUNGE_KEYS.current })
    queries.removeQueries({ queryKey: LOUNGE_KEYS.invitable })
  }, [own.owner, userId, queries])
  const refresh = useRefreshLounges()
  const [device] = useState(deviceId)
  const enter = useCallback((room: Entered) => setOwn({ owner: userId, entered: room, farewell: null }), [userId])
  const claim = useCallback(() => setOwn((o) => (o.owner === userId && o.entered?.auto ? { ...o, entered: { ...o.entered, auto: false } } : o)), [userId])
  const exit = useCallback(() => { setOwn((o) => (o.owner === userId ? { ...o, entered: null, left: o.entered?.id ?? o.left } : o)); void refresh() }, [refresh, userId])
  const say = useCallback((text: string) => setOwn((o) => (o.owner === userId ? { ...o, entered: null, farewell: text, left: o.entered?.id ?? o.left } : o)), [userId])

  // A member of a room is in it: the page enters it by itself while this user is signed in. Only asked while signed in
  // (a signed-out request gets a 401, and each 401 clears the cache), and only for the user who owns this state.
  const current = useCurrentLounge(on && !!userId && mine && !entered).data
  const left = mine ? own.left : undefined
  useEffect(() => {
    if (!on || !userId || !mine || entered || !current || String(current.id) === left) return
    // eslint-disable-next-line react-hooks/set-state-in-effect -- moss says this user is a member: enter the room
    setOwn((o) => (o.owner === userId && !o.entered ? { ...o, entered: { id: String(current.id), auto: true } } : o))
  }, [on, userId, mine, entered, current, left])
  const clearFarewell = useCallback(() => setOwn((o) => ({ ...o, farewell: null })), [])
  const session = useMemo<LoungeSession>(() => (on ? { entered, enter, claim, exit, farewell, clearFarewell } : none), [on, entered, enter, claim, exit, farewell, clearFarewell])
  const url = on && entered ? loungeSocketUrl(entered.id, entered.code) : null
  return (
    <SessionContext.Provider value={session}>
      <LoungeProvider url={url} deviceId={device} onUnauthenticated={exit}>
        <Farewell onFarewell={(text) => { say(text); void refresh() }} />
        {children}
      </LoungeProvider>
    </SessionContext.Provider>
  )
}

const FAREWELL = { removed: 'You were removed from the room.', ended: 'The room ended.' }

/** Ends the session when moss closes the room or removes this member. */
function Farewell({ onFarewell }: { onFarewell: (text: string) => void }) {
  const lounge = useLounge()
  const closed = lounge?.closed
  useEffect(() => { if (closed) onFarewell(FAREWELL[closed.kind]) }, [closed]) // eslint-disable-line react-hooks/exhaustive-deps -- only the news of a closing matters
  return null
}
