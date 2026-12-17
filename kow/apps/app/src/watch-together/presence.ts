// Tells the room whether this device shows the room's player: `here` and `away`. moss counts a device as not watching
// until it sends `here`. A device that does not watch never holds up a gate.
import { useEffect, useRef } from 'react'
import { findMe, isHostLike, sameId } from './roster'
import { useWatchTogether } from './useWatchTogether'

/** Call in the player of `itemId`.
    - The room's own title: `here` when the player attaches, again after each reconnect.
    - Another title (the member's own), or the room's title in a player the room does not drive (`driven` false: a
      room the page entered by itself, before the person joins): `away`.
    - When the player of the room's title closes (Stop, Escape, Back, the mini player's Close): `away`. The host or
      acting host sends `clear_item` instead, and the room goes idle for everyone.
    - A room that moves to a new title sends nothing here: the player of the new title sends `here`.
    Minimize does not close the player, so it sends nothing. */
export function useRoomPresence(itemId: string, driven = true): void {
  const watchTogether = useWatchTogether()
  const latest = useRef(watchTogether)
  useEffect(() => { latest.current = watchTogether })
  const attached = useRef(false)
  // React's strict mode closes and opens an effect once in development: a close is sent only if no open follows it.
  const closing = useRef(0)
  const inRoom = !!watchTogether?.room
  const mine = inRoom && driven && sameId(watchTogether.room!.item_id, itemId)
  const connected = !!watchTogether?.connected

  useEffect(() => {
    const l = latest.current
    if (!l?.room || !connected) return
    if (mine) { attached.current = true; l.send({ t: 'here' }) }
    else if (!attached.current) l.send({ t: 'away' })
  }, [inRoom, mine, connected])

  useEffect(() => {
    window.clearTimeout(closing.current)
    return () => {
      const l = latest.current
      if (!attached.current || !l?.room) return
      const room = l.room
      let msg: { t: 'clear_item' } | { t: 'away' } | null = null
      if (sameId(room.item_id, itemId)) msg = isHostLike(room, findMe(l.members, l.memberId)) ? { t: 'clear_item' } : { t: 'away' }
      else if (room.item_id === null) msg = { t: 'away' } // the room went idle and closed this player
      if (msg) {
        const send = l.send
        const frame = msg
        closing.current = window.setTimeout(() => send(frame), 0)
      }
    }
  }, [itemId])
}
