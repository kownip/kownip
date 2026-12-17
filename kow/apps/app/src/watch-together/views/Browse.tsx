import { useEffect, useRef, useState, type ReactNode } from 'react'
import { AddIcon, ApiError, Avatar, CrownIcon, JoinIcon, LockIcon, WatchTogetherIcon, TextInput } from '@kow/shared'
import { useWatchTogetherList, useRoomItem, previewWatchTogetherRoom, type WatchTogetherListEntry } from '../../queries/watchTogether'
import { joinErrorText, sameId, shortTitle, titleParts } from '../roster'
import { Still } from '../roomTitle'
import { CreateRoomField } from '../StartWatchTogether'
import { FieldRow } from '../FieldRow'
import { useWatchTogetherSession } from '../session'
import { Head } from './sheetHead'

/** How the room lets this person in, when it is not simply open. */
export function access(e: WatchTogetherListEntry): { text: string; lock?: boolean } | undefined {
  if (e.full) return { text: 'Full' }
  if (e.join === 'locked') return { text: 'Code needed', lock: true }
  if (e.join === 'invited') return { text: 'Invited' }
  return undefined
}

/** One room to join: a picture of its title, the name, the title, the host and the size, and a Join button. On a phone
    it simplifies to the room name, member faces, and a large icon-only Join button. A locked room asks for its code
    under the card. */
function RoomCard({ e, asking, onJoin, children }: { e: WatchTogetherListEntry; asking: boolean; onJoin: () => void; children?: ReactNode }) {
  const art = useRoomItem(e.item?.id ?? null, e.item?.kind, null).data
  const title = e.item ? shortTitle(titleParts(e.item.title)) : undefined
  const how = access(e)
  return (
    <li className="wt-room" data-material="well" data-full={e.full || undefined}>
      <Still srcs={art?.stills} className="wt-room-art" />
      <span className="wt-main">
        <b>{e.name}</b>
        <span className="wt-room-title" data-none={title ? undefined : ''}>{title ?? 'No title yet'}</span>
      </span>
      <button type="button" className="btn wt-room-join" data-material="control" disabled={e.full} onClick={onJoin}
        aria-label={`Join ${e.name}${how ? ` (${how.text})` : ''}`} title={e.full ? 'This room is full' : undefined}
        aria-expanded={e.join === 'locked' ? asking : undefined}><JoinIcon /><span className="wt-room-join-label">Join</span></button>
      <div className="wt-room-meta">
        <Faces e={e} />
        <span className="wt-room-who">{e.host.name} · {e.member_count} {e.member_count === 1 ? 'member' : 'members'}</span>
        {how && <span className="wt-room-tag">{how.lock && <LockIcon />}{how.text}</span>}
      </div>
      {children}
    </li>
  )
}

/** The host's face with a crown, in front, and up to 3 other members behind it. */
export function Faces({ e }: { e: WatchTogetherListEntry }) {
  const others = e.members.filter((m) => !sameId(m.id, e.host.id)).slice(0, 3)
  return (
    <span className="wt-faces" aria-hidden="true">
      <span className="wt-face" data-host=""><CrownIcon className="wt-face-crown" /><Avatar name={e.host.name} /></span>
      {others.map((m) => <span key={m.id} className="wt-face"><Avatar name={m.name} /></span>)}
    </span>
  )
}

/** The rooms to join and what a Join does: a locked room asks for its code first (`asking`, `code`). The room this person
    is in is not listed again (`ownListed`). */
export function useRoomJoin() {
  const session = useWatchTogetherSession()
  const list = useWatchTogetherList()
  const [asking, setAsking] = useState<string | null>(null)
  const [code, setCode] = useState('')
  const join = (e: WatchTogetherListEntry) => {
    if (e.join === 'locked') { setAsking(asking === e.id ? null : e.id); setCode(''); return }
    session.enter({ id: e.id })
  }
  const submitCode = (e: WatchTogetherListEntry) => { if (code.trim()) session.enter({ id: e.id, code: code.trim() }) }
  const rooms = list.data?.filter((e) => !session.entered || !sameId(e.id, session.entered.id))
  const ownListed = !!session.entered && !!list.data && rooms!.length < list.data.length
  return { list, rooms, ownListed, asking, code, setCode, join, submitCode }
}

/** The open rooms to join. A locked room asks for its code in place. The room this person is in is not listed again. */
export function RoomList() {
  const { list, rooms, ownListed, asking, code, setCode, join, submitCode } = useRoomJoin()
  return (
    <>
      {!!rooms?.length && (
        <ul className="wt-list" aria-label="Rooms">
          {rooms.map((e) => (
            <RoomCard key={e.id} e={e} asking={asking === e.id} onJoin={() => join(e)}>
              {asking === e.id && (
                <form className="wt-inline wt-room-code" onSubmit={(ev) => { ev.preventDefault(); submitCode(e) }}>
                  <TextInput aria-label={`Code for ${e.name}`} placeholder="Room code" value={code} autoComplete="off" data-autofocus onChange={(ev) => setCode(ev.target.value)} />
                  <button type="submit" className="btn primary" disabled={!code.trim()}>Join</button>
                </form>
              )}
            </RoomCard>
          ))}
        </ul>
      )}
      {list.isSuccess && rooms!.length === 0 && !ownListed && (
        <div className="wt-empty" data-material="well">
          <span className="wt-empty-icon"><WatchTogetherIcon /></span>
          <b>No rooms to join right now.</b>
          <span className="wt-note-small">Start one, or join with a code.</span>
        </div>
      )}
      {list.isError && <p className="wt-note" role="alert">Could not load the rooms.</p>}
    </>
  )
}

/** Join a room by its code: the typed text, what went wrong, and the call. */
export function useJoinByCode() {
  const session = useWatchTogetherSession()
  const [typed, setTyped] = useState('')
  const [problem, setProblem] = useState<string>()
  const [busy, setBusy] = useState(false)
  const submit = async () => {
    const value = typed.trim()
    setBusy(true)
    setProblem(undefined)
    try {
      const preview = await previewWatchTogetherRoom(value)
      session.enter({ id: preview.id, code: value })
    } catch (err) {
      setProblem(joinErrorText(err instanceof ApiError ? err.code : 'unknown'))
    } finally {
      setBusy(false)
    }
  }
  return { typed, change: (v: string) => { setTyped(v); setProblem(undefined) }, problem, busy, canSubmit: !busy && !!typed.trim(), submit }
}

/** The "Join with a code" field and its Join button. With `onCancel` it is the popover's version (see `FieldRow`). */
export function JoinWithCode({ onCancel }: { onCancel?: () => void } = {}) {
  const code = useJoinByCode()
  return (
    <FieldRow from="join" label="Join with a code" placeholder="Join with a code" value={code.typed} onChange={code.change}
      canSubmit={code.canSubmit} submitLabel="Join" icon={<JoinIcon />} onSubmit={() => void code.submit()} onCancel={onCancel} problem={code.problem} />
  )
}

/** The note a room leaves behind ("The host ended the room."), with OK. */
export function Farewell() {
  const session = useWatchTogetherSession()
  if (!session.farewell) return null
  return <p className="wt-note" role="status">{session.farewell} <button type="button" className="wt-link" onClick={session.clearFarewell}>OK</button></p>
}

/** The popover's two actions side by side. Each opens its field in their place: Join with code asks for a code, Create
    room for an optional name. Cancel brings the two buttons back, with focus on the one that was used. */
export function BrowseActions() {
  const [open, setOpen] = useState<'join' | 'create' | null>(null)
  const [back, setBack] = useState<'join' | 'create' | null>(null)
  const pair = useRef<HTMLDivElement>(null)
  useEffect(() => { if (!open && back) pair.current?.querySelector<HTMLButtonElement>(`[data-act="${back}"]`)?.focus() }, [open, back])
  const cancel = () => { setBack(open); setOpen(null) }
  return (
    <div className="wt-browse-foot">
      {open === 'join' && <JoinWithCode onCancel={cancel} />}
      {open === 'create' && <CreateRoomField onCancel={cancel} />}
      {!open && (
        <div className="wt-pair" ref={pair} data-back={back ?? undefined}>
          <button type="button" className="btn wt-start" data-material="control" data-act="join" onClick={() => setOpen('join')}><JoinIcon />Join with code</button>
          <button type="button" className="btn primary wt-start" data-act="create" onClick={() => setOpen('create')}><AddIcon />Create room</button>
        </div>
      )}
    </div>
  )
}

export function Browse() {
  return (
    <section className="wt-view" aria-label="Watch Together">
      <Head title="Watch Together" />
      <Farewell />
      <RoomList />
      <BrowseActions />
    </section>
  )
}
