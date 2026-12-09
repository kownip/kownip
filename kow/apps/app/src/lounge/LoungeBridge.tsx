// Ties the page to the room: the player follows the room's title when this device watches it, a join notice asks when it
// does not. A member's page enters the room by itself (LoungeRoot), so there is no "member, not entered" state.
import { createContext, useContext, useEffect, useEffectEvent, useMemo, useRef, useState, type ReactNode } from 'react'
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
  // `play` is a new function on every render of the player host (a join page that goes home re-renders it), so it is read
  // from a ref: an effect that depended on it would open the title again on each of them.
  const playRef = useRef(play)
  useEffect(() => { playRef.current = play })

  // The room's title (null for none, undefined outside a room) and whether this page opens it by itself. Settled in the
  // render that brings the title, with who is the host and what the player shows in that render.
  const place = room ? item : undefined
  const [turn, setTurn] = useState<{ place: string | null | undefined; auto: boolean }>({ place: undefined, auto: false })
  if (place !== turn.place) {
    const prev = turn.place
    // A room the page entered by itself drives nothing until the person joins: only the host's own Play opens a player.
    const auto = !!place && (autoEntered ? prev !== undefined && hostLike
      : prev === undefined || hostLike || (prev !== null && openItem === prev) || openItem === place)
    setTurn({ place, auto })
    setStarted(null)
    setOpening(auto ? place : null)
  }
  const starter = useEffectEvent(() => (lounge?.room ? lounge.members.find((m) => sameId(m.id, lounge.room!.changed_by))?.name ?? hostOf(lounge.room, lounge.members)?.name : undefined) ?? 'The host')
  useEffect(() => {
    const { place: id, auto } = turn
    if (!id) return
    let live = true
    const by = starter()
    // No retry, even when moss does not answer: the player waits for this, and it opens without the title's name.
    void client.fetchQuery({ queryKey: LOUNGE_KEYS.current, queryFn: currentLounge, staleTime: 0, retry: false }).catch(() => null).then((cur) => {
      if (!live) return
      const title = cur?.item?.title ?? ''
      if (auto) playRef.current({ id, title })
      else setStarted({ item: id, title, by })
    })
    return () => { live = false }
  }, [turn, client])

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

