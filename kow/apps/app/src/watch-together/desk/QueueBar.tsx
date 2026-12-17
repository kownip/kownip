// The room's queue: one slim row under the player. The title that plays now first (on the wide page), then the queued titles (the first is
// marked Next), then, dimmer, what plays when the queue is empty. The host moves, removes and starts titles, and answers requests; a member removes only
// their own and adds or asks as the room's rule allows.
import { Menu, useToast } from '@kow/shared'
import { useQueueCard, useQueueCards } from '../../queries/watchTogether'
import type { QueueEntry, SuggestReason, Suggested } from '../protocol'
import { addMode, findMe, noTitle, sameId } from '../roster'
import { noteAsked } from '../roomPlay'
import { Still } from '../roomTitle'
import { useWatchTogether } from '../useWatchTogether'
import './QueueBar.css'

export const REASON_LABEL: Record<SuggestReason, string> = {
  next_episode: 'Next episode',
  next_in_collection: 'Next in collection',
  continue_watching: 'Continue watching',
  room_history: 'Watched here before',
  latest_added: 'Recently added',
  same_genre: 'Same genre',
  latest_added_any: 'Recently added',
  pick: 'Pick for you',
}

function CardFace({ id, mark, dim }: { id: string | number; mark?: string; dim?: boolean }) {
  const card = useQueueCard(id).data
  return (
    <>
      <Still srcs={card?.srcs} className="qb-thumb" />
      <span className="qb-text">
        <span className="qb-mark" data-dim={dim || undefined}>{mark ?? ' '}</span>
        <span className="qb-title">{card?.title ?? '…'}</span>
        {card?.sub && <span className="qb-sub">{card.sub}</span>}
      </span>
    </>
  )
}

function EntryCard({ entry, index, last }: { entry: QueueEntry; index: number; last: boolean }) {
  const watchTogether = useWatchTogether()!
  const room = watchTogether.room!
  const me = findMe(watchTogether.members, watchTogether.memberId)
  const host = addMode(room, me) === 'host'
  const mine = !!me && sameId(entry.added_by, me.user_id)
  const title = useQueueCard(entry.item_id).data?.title ?? 'title'
  const send: typeof watchTogether.send = (msg) => { noteAsked(); watchTogether.send(msg) }
  const face = <CardFace id={entry.item_id} mark={index === 0 ? 'Next' : undefined} />
  if (!host && !mine) return <li className="qb-card" data-queued>{face}</li>
  const items = host
    ? [
        { label: 'Play now', onSelect: () => send({ t: 'set_item', item_id: entry.item_id }) },
        { label: 'Move earlier', onSelect: () => send({ t: 'queue_move', id: entry.id, to: index - 1 }), disabled: index === 0 },
        { label: 'Move later', onSelect: () => send({ t: 'queue_move', id: entry.id, to: index + 1 }), disabled: last },
        { label: 'Remove', tone: 'danger' as const, onSelect: () => send({ t: 'queue_remove', id: entry.id }) },
      ]
    : [{ label: 'Remove', tone: 'danger' as const, onSelect: () => send({ t: 'queue_remove', id: entry.id }) }]
  return (
    <li className="qb-item" data-queued>
      <Menu label={`${title}, in the queue`} triggerLabel={`${title}, queue options`} triggerClassName="qb-card" items={items}>{face}</Menu>
    </li>
  )
}

function SuggestedCard({ s }: { s: Suggested }) {
  const watchTogether = useWatchTogether()!
  const toast = useToast()
  const room = watchTogether.room!
  const mode = addMode(room, findMe(watchTogether.members, watchTogether.memberId))
  const title = useQueueCard(s.item_id).data?.title ?? 'title'
  const face = <CardFace id={s.item_id} mark={REASON_LABEL[s.reason]} dim />
  if (mode === 'none') return <li className="qb-card" data-suggested>{face}</li>
  const ask = mode === 'ask'
  const click = () => {
    noteAsked()
    watchTogether.send(ask ? { t: 'queue_request', item_id: s.item_id } : { t: 'queue_add', item_id: s.item_id, at: 'end' })
    toast(ask ? 'Sent to the host' : 'Added to the queue')
  }
  return (
    <li className="qb-item" data-suggested>
      <button type="button" className="qb-card" aria-label={ask ? `Ask the host to add ${title}` : `Add ${title} to the queue`} onClick={click}>{face}</button>
    </li>
  )
}

function Requests() {
  const watchTogether = useWatchTogether()!
  const requests = watchTogether.room!.requests
  const cards = useQueueCards(requests.map((r) => r.item_id))
  if (requests.length === 0) return null
  const items = requests.flatMap((r, i) => {
    const who = watchTogether.members.find((m) => sameId(m.user_id, r.by))?.name ?? 'Someone'
    const title = cards[i]?.title ?? 'a title'
    return [
      { group: `${who} asks for ${title}` },
      { label: 'Accept', key: `a${r.id}`, onSelect: () => { noteAsked(); watchTogether.send({ t: 'request_answer', id: r.id, accept: true }) } },
      { label: 'Decline', key: `d${r.id}`, onSelect: () => { noteAsked(); watchTogether.send({ t: 'request_answer', id: r.id, accept: false }) } },
    ]
  })
  return <Menu label="Requests" triggerClassName="btn qb-requests" items={items}>Requests · {requests.length}</Menu>
}

function MyRequests() {
  const watchTogether = useWatchTogether()!
  const me = findMe(watchTogether.members, watchTogether.memberId)
  const mine = watchTogether.room!.requests.filter((r) => me && sameId(r.by, me.user_id))
  if (mine.length === 0) return null
  return <p className="qb-wait">Waiting for the host · {mine.length}</p>
}

/** The queue bar. Mount it in a room, under the player. `now`: the title that plays comes first, for a page with no Now
    Playing card of its own (the wide Watch Together page). */
export function QueueBar({ now = false }: { now?: boolean }) {
  const watchTogether = useWatchTogether()
  const room = watchTogether?.room
  if (!watchTogether || !room) return null
  const host = addMode(room, findMe(watchTogether.members, watchTogether.memberId)) === 'host'
  return (
    <section className="qb" aria-label="Queue">
      <div className="qb-head">
        <h2 className="qb-h">Queue</h2>
        {host ? <Requests /> : <MyRequests />}
      </div>
      <ul className="qb-row">
        {now && !noTitle(room) && <li className="qb-card" data-now><CardFace id={room.item_id!} mark="Now playing" /></li>}
        {room.queue.map((e, i) => <EntryCard key={e.id} entry={e} index={i} last={i === room.queue.length - 1} />)}
        {!(now && !noTitle(room)) && room.queue.length === 0 && <li className="qb-empty">Nothing queued.</li>}
        {room.suggested.length > 0 && <li className="qb-divider" role="separator" aria-hidden="true" />}
        {room.suggested.map((s) => <SuggestedCard key={s.item_id} s={s} />)}
      </ul>
    </section>
  )
}
