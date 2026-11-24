// Play in a room. The host (or acting host) sends a title to the room instead of opening a personal player; every
// other case plays as before. Errors that answer a `set_item` show as a toast (`SetItemAnswers`, mounted once).
import { useContext, useEffect } from 'react'
import { useToast } from '@kow/shared'
import { PlayContext, type PlayFn } from '../player/context'
import { findMe, isHostLike, roomErrorText, sameId } from './roster'
import { useLounge } from './useLounge'

const ASKED_MS = 5000
let askedAt = 0

/** The play function of the page: in a room as host, a title other than the room's goes to the room (`set_item`).
    On the room's own title, or as a member, or outside a room, it plays as `PlayContext` does. */
export function useRoomPlay(): PlayFn {
  const play = useContext(PlayContext)
  const lounge = useLounge()
  const room = lounge?.room
  if (!lounge || !room || !isHostLike(room, findMe(lounge.members, lounge.memberId))) return play
  return (item) => {
    if (sameId(room.item_id, item.id)) return play(item)
    askedAt = Date.now()
    lounge.send({ t: 'set_item', item_id: item.id })
  }
}

/** The room's answer to a recent `set_item` that was refused (no file, not allowed). Mount once. */
export function SetItemAnswers() {
  const problem = useLounge()?.problem
  const toast = useToast()
  useEffect(() => {
    if (!problem || Date.now() - askedAt > ASKED_MS) return
    askedAt = 0
    const text = roomErrorText(problem.code)
    if (text) toast(text)
  }, [problem]) // eslint-disable-line react-hooks/exhaustive-deps -- only a new error matters
  return null
}
