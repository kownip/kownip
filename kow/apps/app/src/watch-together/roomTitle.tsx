// What the room plays, for the pill and the Now Playing card: the title's parts, its pictures and its length.
import { useEffect, useState } from 'react'
import { WatchTogetherIcon } from '@kow/shared'
import { useCurrentWatchTogetherRoom, useRoomItem, type WatchTogetherItemRef, type RoomItem } from '../queries/watchTogether'
import { sameId, titleParts, type TitleParts } from './roster'
import { useWatchTogether } from './useWatchTogether'

export interface RoomTitle {
  /** The room's title as moss names it; undefined while the room has none or it is not loaded. */
  ref?: WatchTogetherItemRef
  parts?: TitleParts
  info?: RoomItem
  /** The room's join code. */
  code?: string
}

export function useRoomTitle(): RoomTitle {
  const room = useWatchTogether()?.room ?? null
  const current = useCurrentWatchTogetherRoom(!!room)
  const item = current.data?.item
  const ref = room && item && sameId(item.id, room.item_id) ? item : undefined
  const info = useRoomItem(ref ? room!.item_id : null, ref?.kind, room?.file_id)
  // The cached room still names an older title: ask again (the bridge also does, on each change).
  const stale = !!room && room.item_id !== null && !!current.data && !ref && !current.isFetching
  const { refetch } = current
  useEffect(() => { if (stale) void refetch() }, [stale, refetch])
  return { ref, parts: ref ? titleParts(ref.title) : undefined, info: info.data, code: current.data?.code }
}

/** The room's picture: the first of `srcs` that loads, else the Watch Together icon on a disc. */
export function Still({ srcs, className }: { srcs: string[] | undefined; className: string }) {
  const [failed, setFailed] = useState<string[]>([])
  const src = srcs?.find((s) => !failed.includes(s))
  return (
    <span className={className} aria-hidden="true">
      {src ? <img src={src} alt="" onError={() => setFailed((f) => [...f, src])} /> : <WatchTogetherIcon />}
    </span>
  )
}
