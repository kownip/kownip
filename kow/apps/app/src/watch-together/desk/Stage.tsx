// The room's screen on the Watch Together page: the one player docked here (player/stage.tsx), or what stands in for it.
import { useEffect, useEffectEvent, useState } from 'react'
import { MovieIcon, OpenPlayerIcon, PlayIcon } from '@kow/shared'
import { StageSlot, useStage } from '../../player/stage'
import { useOpenItem, useRawPlay } from '../../player/context'
import { useJoinNotice } from '../WatchTogetherBridge'
import { Still, useRoomTitle } from '../roomTitle'
import { findMe, hostOf, isHostLike, noTitle, sameId, shortTitle } from '../roster'
import { useWatchTogether } from '../useWatchTogether'

/** No title: say so. Else the title's picture while its player loads, and Watch here and Open player after the person
    stopped it on this page (`stopped`). */
function Standin({ stopped }: { stopped: boolean }) {
  const watchTogether = useWatchTogether()!
  const room = watchTogether.room!
  const play = useRawPlay()
  const notice = useJoinNotice().notice
  const title = useRoomTitle()
  if (noTitle(room)) {
    const like = isHostLike(room, findMe(watchTogether.members, watchTogether.memberId))
    const host = hostOf(room, watchTogether.members)
    return (
      <div className="dk-stage-in" data-material="pending">
        <span className="dk-stage-icon" aria-hidden="true"><MovieIcon /></span>
        <b>No title yet</b>
        {watchTogether.stoppedBy && <span className="dk-note" role="status">{watchTogether.stoppedBy} stopped the video</span>}
        <span className="dk-note">{like ? 'Play any title to watch it here.' : `${host?.name ?? 'The host'} picks what to watch.`}</span>
      </div>
    )
  }
  const name = title.parts ? shortTitle(title.parts) : title.ref?.title ?? ''
  const item = { id: String(room.item_id), title: title.ref?.title ?? notice?.title ?? '' }
  return (
    <div className="dk-stage-in">
      <Still srcs={title.info?.stills} className="dk-stage-still" />
      <div className="dk-stage-cap">
        <span className="dk-label">{notice?.by ? `${notice.by} started` : 'Now playing'}</span>
        <b>{name}</b>
        {stopped && (
          <div className="dk-acts">
            <button type="button" className="btn primary" onClick={() => play(item)}><PlayIcon />Watch here</button>
            <button type="button" className="btn" data-material="control" onClick={() => play({ ...item, page: true })}><OpenPlayerIcon />Open player</button>
          </div>
        )}
      </div>
    </div>
  )
}

/** The room's title plays here by itself while the page is open: when the page opens, and when the room starts a title.
    A title the person stopped on this page waits for Watch here. */
export function Stage() {
  const room = useWatchTogether()!.room!
  const item = noTitle(room) ? null : String(room.item_id)
  const openItem = useOpenItem()
  const stage = useStage()
  const play = useRawPlay()
  const title = useRoomTitle()
  const notice = useJoinNotice().notice
  // The title the person stopped here: its player closed while the room kept it.
  const [stopped, setStopped] = useState<string | null>(null)
  const [shown, setShown] = useState(openItem)
  if (openItem !== shown) {
    setShown(openItem)
    if (item && sameId(shown, item) && !sameId(openItem, item)) setStopped(item)
  }
  const wait = !!item && stopped === item
  // Only once the player knows this slot: a play before that would open the player page.
  const start = !!item && !wait && !sameId(openItem, item) && sameId(stage.item, item)
  const load = useEffectEvent((id: string) => play({ id, title: title.ref?.title ?? notice?.title ?? '' }))
  useEffect(() => { if (start && item) load(item) }, [start, item])
  return (
    <StageSlot item={item} className="dk-stage">
      <Standin stopped={wait} />
    </StageSlot>
  )
}
