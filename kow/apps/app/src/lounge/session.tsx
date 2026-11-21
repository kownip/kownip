// Which room this page is in. The socket opens when a room is entered and closes when it is left.
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'
import { deviceId, loungeSocketUrl, useRefreshLounges } from './api'
import { LoungeProvider } from './LoungeProvider'
import { useLounge } from './useLounge'

export interface Entered {
  id: string
  /** The join code, for a room that is closed or hidden and not yet joined. */
  code?: string
}

export interface LoungeSession {
  entered: Entered | null
  /** Open the room's socket. */
  enter(room: Entered): void
  /** Close it: the page plays on its own again. Send `leave` first to give the membership up. */
  exit(): void
  /** What to tell the person after the room ended or removed them; null when nothing. */
  farewell: string | null
  clearFarewell(): void
}

/** Without a LoungeRoot (a bare component in a test) there is no room and entering does nothing. */
const none: LoungeSession = { entered: null, enter: () => {}, exit: () => {}, farewell: null, clearFarewell: () => {} }

export const SessionContext = createContext<LoungeSession>(none)

export const useLoungeSession = (): LoungeSession => useContext(SessionContext)

/** Keeps the page's room, above the player so the stream outlives the page. Wrap `PlayerProvider` in it. */
export function LoungeRoot({ children }: { children: ReactNode }) {
  const [entered, setEntered] = useState<Entered | null>(null)
  const [farewell, setFarewell] = useState<string | null>(null)
  const refresh = useRefreshLounges()
  const [device] = useState(deviceId)
  const enter = useCallback((room: Entered) => { setFarewell(null); setEntered(room) }, [])
  const exit = useCallback(() => { setEntered(null); void refresh() }, [refresh])
  const session = useMemo<LoungeSession>(() => ({ entered, enter, exit, farewell, clearFarewell: () => setFarewell(null) }), [entered, enter, exit, farewell])
  const url = entered ? loungeSocketUrl(entered.id, entered.code) : null
  return (
    <SessionContext.Provider value={session}>
      <LoungeProvider url={url} deviceId={device}>
        <Farewell onFarewell={(text) => { setFarewell(text); exit() }} />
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
