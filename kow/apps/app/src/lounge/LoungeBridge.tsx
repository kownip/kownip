// Ties the page to the room: the player follows the room's title when this device watches it, a join notice asks when it
// does not. A member's page enters the room by itself (LoungeRoot), so there is no "member, not entered" state.
import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useOpenItem, useRawPlay } from '../player/context'
import { LOUNGE_KEYS, currentLounge, useCurrentLounge } from '../queries/lounges'
import { findMe, hostOf, isHostLike, sameId } from './roster'
import { useLounge } from './useLounge'
import { useLoungeSession } from './session'

/** The room's title while this device does not show it. The pill shows it with a Join button. `by`: who started it, set
    only when it started while this person was in the room (the pill then says "Sam started Heat"). */
export interface JoinNotice { item: string; title: string; by: string | null }

export interface NoticeApi {
  notice: JoinNotice | null
  /** Opens the room's player. */
  join(): void
}

/** Exported for tests; the app reads it through `useJoinNotice`. */
export const NoticeContext = createContext<NoticeApi>({ notice: null, join: () => {} })

/** The join notice of the room, for the Lounge pill. */
export const useJoinNotice = (): NoticeApi => useContext(NoticeContext)

/** Opens or switches the player on a new room title only when:
    - this user is the host or acting host (their own Play set the title), or
    - this device already shows the room's player (the room's previous title, in the corner or on the player page), or
    - it is the first title since the person joined the room (a code, an invite link, a room in the list). A room the page
      entered by itself (a reload, a sign-in) never opens a player for its first title: the join notice asks.
    In every other case the pill offers Join. It offers Join at any time this device does not show the room's title (the
    person closed the player, or never opened it). A room with no title opens nothing.
    Wrap the routes in it, so the pill can read the notice. */
export function LoungeBridge({ children }: { children?: ReactNode }) {
  const lounge = useLounge()
  const play = useRawPlay()
  const openItem = useOpenItem()
  const client = useQueryClient()
  const autoEntered = !!useLoungeSession().entered?.auto
  const room = lounge?.room ?? null
  const item = room?.item_id != null ? String(room.item_id) : null
  const hostLike = !!room && !!lounge && isHostLike(room, findMe(lounge.members, lounge.memberId))
  // Who started the current title, when it started while this page was in the room.
  const [started, setStarted] = useState<JoinNotice | null>(null)
  // A title this page opens by itself: no Join until the player shows it (else the pill offers Join for a moment).
  const [opening, setOpening] = useState<string | null>(null)
  // Read only: the fetch on each title change below fills it, and the pill keeps it fresh.
  const current = useCurrentLounge(false)
  // The room's title at the last change: undefined until the page has seen the room once.
  const seen = useRef<string | null | undefined>(undefined)
  const opened = useRef<string | null>(null)
  // `play` is a new function on every render of the player host (a join page that goes home re-renders it), so it is read
  // from a ref: an effect that depended on it would cancel the open in flight and then skip it as already opened.
  const playRef = useRef(play)
  const latest = useRef({ hostLike, openItem, lounge, autoEntered })
  useEffect(() => { playRef.current = play; latest.current = { hostLike, openItem, lounge, autoEntered } })

  const inRoom = !!room
  useEffect(() => {
    if (!inRoom) { seen.current = undefined; opened.current = null; setStarted(null); setOpening(null); return } // eslint-disable-line react-hooks/set-state-in-effect -- the room went away: drop its notice
    const prev = seen.current
    if (prev === item) return
    seen.current = item
    setStarted(null)
    setOpening(null)
    if (!item) { opened.current = null; return }
    const now = latest.current
    // A room the page entered by itself drives nothing until the person joins: only the host's own Play opens a player.
    const auto = now.autoEntered ? prev !== undefined && now.hostLike
      : prev === undefined || now.hostLike || (prev !== null && now.openItem === prev) || now.openItem === item
    // No retry, even when moss does not answer: the player waits for this, and it opens without the title's name.
    const fetched = client.fetchQuery({ queryKey: LOUNGE_KEYS.current, queryFn: currentLounge, staleTime: 0, retry: false }).catch(() => null)
    if (auto) {
      opened.current = item
      setOpening(item)
      void fetched.then((cur) => { if (opened.current === item) playRef.current({ id: item, title: cur?.item?.title ?? '' }) })
      return
    }
    opened.current = null
    const l = now.lounge
    const by = l?.room ? (l.members.find((m) => sameId(m.id, l.room!.changed_by))?.name ?? hostOf(l.room, l.members)?.name ?? 'The host') : 'The host'
    void fetched.then((cur) => {
      if (seen.current !== item) return
      setStarted({ item, title: cur?.item?.title ?? '', by })
    })
  }, [item, inRoom, client])

  // The person opened the room's title some other way (the Now Playing card): "Sam started Heat" is answered.
  // (A room entered by itself keeps it: the open player of that title is the person's own until they join.)
  if (started && openItem === started.item && !autoEntered) setStarted(null)
  if (opening && openItem === opening) setOpening(null)

  const ref = current.data?.item && item && sameId(current.data.item.id, item) ? current.data.item : undefined
  const title = started?.item === item ? started.title : ref?.title
  const away = !!item && opening !== item && (openItem !== item || (autoEntered && started?.item === item))
  const notice = useMemo<JoinNotice | null>(
    () => (away && title ? { item: item!, title, by: started?.item === item ? started.by : null } : null),
    [away, item, title, started],
  )

  const api = useMemo<NoticeApi>(() => ({
    notice,
    join: () => {
      if (!notice) return
      setStarted(null)
      setOpening(notice.item)
      playRef.current({ id: notice.item, title: notice.title })
    },
  }), [notice])
  return <NoticeContext.Provider value={api}>{children}</NoticeContext.Provider>
}

