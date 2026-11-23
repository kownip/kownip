// The Lounge action on a title's page. Not in a room: "Start a Lounge Room". The host (or the acting host) of a room:
// "Play in Lounge Room" for another title, "Open player" for the room's own. Other members get nothing here.
import { useEffect, useRef } from 'react'
import { HeroButton, LoungeIcon, PlayIcon, useToast } from '@kow/shared'
import { usePlay } from '../player/context'
import { StartLoungeButton } from './StartLounge'
import { findMe, isHostLike, roomErrorText, sameId } from './roster'
import { useLoungeSession } from './session'
import { useLounge } from './useLounge'

const ASKED_MS = 5000

export function TitleLoungeAction({ itemId, label, sub }: { itemId: string; label: string; sub?: string }) {
  const lounge = useLounge()
  const session = useLoungeSession()
  const play = usePlay()
  const toast = useToast()
  const asked = useRef(0)
  const problem = lounge?.problem
  // An error that comes soon after this page sent `set_item` is the answer to it.
  useEffect(() => {
    if (!problem || Date.now() - asked.current > ASKED_MS) return
    asked.current = 0
    const text = roomErrorText(problem.code)
    if (text) toast(text)
  }, [problem]) // eslint-disable-line react-hooks/exhaustive-deps -- only a new error matters
  const room = lounge?.room
  if (!room) return session.entered ? null : <StartLoungeButton itemId={itemId} />
  if (!isHostLike(room, findMe(lounge.members, lounge.memberId))) return null
  if (sameId(room.item_id, itemId)) {
    return (
      <HeroButton aria-label="Open player" title="Open player" onClick={() => play({ id: itemId, title: label, sub })}>
        <LoungeIcon /><span className="td-lbl">Open player</span>
      </HeroButton>
    )
  }
  // The room tells everyone when the title is set, and the player opens then (LoungeBridge). It does not open on a refusal.
  const choose = () => {
    asked.current = Date.now()
    lounge.send({ t: 'set_item', item_id: itemId })
  }
  return (
    <HeroButton aria-label="Play in Lounge Room" title="Play in Lounge Room" onClick={choose}>
      <PlayIcon /><span className="td-lbl">Play in Lounge Room</span>
    </HeroButton>
  )
}
