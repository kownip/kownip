import { useState, type ReactNode } from 'react'
import { Avatar, ConfirmDialog, CrownIcon, Menu } from '@kow/shared'
import { isActing, isHost, isHostLike, findMe, markOf, MARK_LABEL, sameId, type MarkKind } from '../roster'
import type { Member } from '../protocol'
import { useWatchTogether } from '../useWatchTogether'

/* ---- in a room ---- */

function MarkText({ kind }: { kind: MarkKind }) {
  return <span className="wt-mark" data-mark={kind}>{MARK_LABEL[kind]}</span>
}

/** The colour of a member's status dot: in sync, quiet (idle or offline), or asking for attention. */
export const dotOf = (kind: MarkKind): 'sync' | 'quiet' | 'warn' => (kind === 'sync' ? 'sync' : kind === 'idle' || kind === 'offline' ? 'quiet' : 'warn')

/** One member: avatar with the status dot, name, crown or Acting host, and the mark. With `actions` (the host or acting
    host looking at someone they may act on) the whole row is a button that opens a menu of them. */
export function MemberRow({ m, children, plain, actions }: { m: Member; children?: ReactNode; plain?: boolean; actions?: MemberAction[] }) {
  const watchTogether = useWatchTogether()!
  const room = watchTogether.room!
  const host = isHost(room, m)
  const acting = isActing(room, m)
  const kind = markOf(m, room)
  const body = (
    <>
      <span className="wt-avatar"><Avatar name={m.name} />{!plain && <i className="wt-dot" data-dot={dotOf(kind)} aria-hidden="true" />}</span>
      <span className="wt-name-wrap">
        <span className="wt-name">{m.name}</span>
        {host && <span className="wt-crown" role="img" aria-label="Host"><CrownIcon /></span>}
      </span>
      {acting && <span className="wt-mark">Acting host</span>}
      {plain ? kind !== 'sync' && <MarkText kind={kind} /> : <span className="wt-state-text" data-mark={kind}>{MARK_LABEL[kind]}</span>}
    </>
  )
  return (
    <li className="wt-member" data-offline={!m.connected || undefined} data-acts={actions?.length ? '' : undefined}>
      {actions?.length
        ? <Menu label={`Actions for ${m.name}`} triggerLabel={`${m.name}, ${MARK_LABEL[kind]}. Actions`} triggerTitle={m.name} triggerClassName="wt-member-btn" phoneAlign="end"
            items={actions.map((x) => ({ label: x.label, tone: x.tone, onSelect: x.onSelect }))}>{body}</Menu>
        : body}
      {children}
    </li>
  )
}

/** What the host or acting host may do to each member, with Remove from room asking first. `confirm` is the dialog to render. */
export function useMemberMenu(): { actionsFor: (m: Member) => MemberAction[]; confirm: ReactNode } {
  const watchTogether = useWatchTogether()!
  const actionsFor = useMemberActions()
  const [removing, setRemoving] = useState<Member | null>(null)
  const confirm = removing && (
    <ConfirmDialog layer="page" title={`Remove ${removing.name}?`} confirmLabel="Remove from room" tone="danger"
      onCancel={() => setRemoving(null)} onConfirm={() => { watchTogether.send({ t: 'kick', member: removing.id }); setRemoving(null) }}>
      {removing.name} leaves the room now.
    </ConfirmDialog>
  )
  return { actionsFor: (m) => actionsFor(m).map((x) => (x.id === 'kick' ? { ...x, onSelect: () => setRemoving(m) } : x)), confirm }
}

/** The members, each row with its menu for the host or acting host. Remove from room asks first. */
export function MemberList({ className, panel }: { className?: string; panel?: boolean }) {
  const watchTogether = useWatchTogether()!
  const { actionsFor, confirm } = useMemberMenu()
  return (
    <>
      <ul className={['wt-members', className].filter(Boolean).join(' ')} aria-label="Members" data-material={panel ? 'panel' : undefined}>
        {watchTogether.members.map((m) => <MemberRow key={String(m.id)} m={m} actions={actionsFor(m)} />)}
      </ul>
      {confirm}
    </>
  )
}

export interface MemberAction { id: 'transfer' | 'acting' | 'kick'; label: string; tone?: 'danger'; onSelect: () => void }

/** What the person may do to another member. Empty for themselves and for someone who is not the host or acting host.
    - Make host: the host, for a connected member.
    - Make acting host: the acting host, for a connected member with their own access who is not the host.
    - Remove from room: the host for anyone, the acting host for anyone but the host. */
export function useMemberActions(): (m: Member) => MemberAction[] {
  const watchTogether = useWatchTogether()!
  const room = watchTogether.room!
  const me = findMe(watchTogether.members, watchTogether.memberId)
  const like = isHostLike(room, me)
  const imHost = !!me && isHost(room, me)
  return (m) => {
    if (!like || (me && sameId(m.id, me.id))) return []
    const targetHost = isHost(room, m)
    return [
      ...(imHost && m.connected ? [{ id: 'transfer' as const, label: 'Make host', onSelect: () => watchTogether.send({ t: 'transfer', member: m.id }) }] : []),
      ...(!imHost && !targetHost && m.connected && m.own_access ? [{ id: 'acting' as const, label: 'Make acting host', onSelect: () => watchTogether.send({ t: 'transfer_acting', member: m.id }) }] : []),
      ...(imHost || !targetHost ? [{ id: 'kick' as const, label: 'Remove from room', tone: 'danger' as const, onSelect: () => watchTogether.send({ t: 'kick', member: m.id }) }] : []),
    ]
  }
}
