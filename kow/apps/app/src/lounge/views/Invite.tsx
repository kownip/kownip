import { useState } from 'react'
import { AddIcon, Avatar, CheckIcon, CloneIcon, ConfirmDialog, LinkIcon, SearchIcon, TextInput } from '@kow/shared'
import { useCurrentLounge, useInvitable, type LoungeInvitable } from '../../queries/lounges'
import { isHostLike, findMe } from '../roster'
import { useLoungeSession } from '../session'
import { useLounge } from '../useLounge'
import { Head } from './sheetHead'
import { IconAct } from './NowPlaying'

/* ---- invite ---- */

export function InviteView({ onBack }: { onBack: () => void }) {
  return (
    <section className="lg-view" aria-label="Invite">
      <Head title="Invite" onBack={onBack} />
      <InviteBody />
    </section>
  )
}

/** Find people to invite (the host or acting host; moss refuses anyone else), then the code with Copy invite link and
    Copy code. A guest sees the field turned off, and shares the link or the code. */
export function InviteBody() {
  const lounge = useLounge()!
  const session = useLoungeSession()
  const id = session.entered?.id
  const room = lounge.room!
  const like = isHostLike(room, findMe(lounge.members, lounge.memberId))
  const [find, setFind] = useState('')
  const [sent, setSent] = useState<string[]>([])
  const [ask, setAsk] = useState<LoungeInvitable | null>(null)
  // Only the host or acting host gets the people to invite.
  const people = useInvitable(like ? id : undefined)
  const shown = (people.data ?? []).filter((u) => u.name.toLowerCase().includes(find.trim().toLowerCase()))
  const uninvite = (u: LoungeInvitable) => {
    lounge.send({ t: 'uninvite', user_id: u.id })
    setSent((list) => list.filter((id) => id !== u.id))
  }
  const invite = (u: LoungeInvitable, share: boolean) => {
    lounge.send({ t: 'invite', user_ids: [u.id] })
    if (share) lounge.send({ t: 'share', user_ids: [u.id] })
    setSent((list) => [...list, u.id])
    setAsk(null)
  }
  return (
    <>
      <div className="lg-find">
        <SearchIcon />
        <TextInput aria-label="Find people to invite" placeholder={like ? 'Find people to invite' : 'Only the host can invite people'} disabled={!like}
          value={find} autoComplete="off" onChange={(e) => setFind(e.target.value)} />
      </div>
      {like && (
        <>
          <ul className="lg-people" aria-label="People">
            {shown.map((u) => {
              const on = sent.includes(u.id)
              return (
                <li key={u.id} className="lg-person" data-sent={on || undefined}>
                  <span className="lg-avatar"><Avatar name={u.name} /></span>
                  <span className="lg-main">
                    <b>{u.name}</b>
                    {on ? <span>Invited</span> : !u.own_access && <span className="lg-person-warn">Can't open this title</span>}
                  </span>
                  <button type="button" className="icon-btn lg-join" data-material="control" data-on={on || undefined}
                    aria-label={on ? `Uninvite ${u.name}` : `Invite ${u.name}`} title={on ? 'Uninvite' : 'Invite'}
                    onClick={() => (on ? uninvite(u) : u.own_access ? invite(u, false) : setAsk(u))}>{on ? <CheckIcon /> : <AddIcon />}</button>
                </li>
              )
            })}
          </ul>
          {people.isSuccess && shown.length === 0 && <p className="lg-note">No one to invite.</p>}
          {people.isError && <p className="lg-note" role="alert">Could not load the people.</p>}
        </>
      )}
      <h3 className="lg-sub">Share</h3>
      <CodeCard />
      {ask && (
        <ConfirmDialog layer="page" title="Share this title?" confirmLabel="Share" onCancel={() => setAsk(null)} onConfirm={() => invite(ask, true)}>
          {ask.name} can't access this title. Share it for this room?
        </ConfirmDialog>
      )}
    </>
  )
}

/** The room code with Copy invite link and Copy code. */
export function CodeCard() {
  const code = useCurrentLounge().data?.code
  const [copied, setCopied] = useState<'link' | 'code' | null>(null)
  const link = code ? inviteLink(code) : ''
  const copy = (what: 'link' | 'code') => {
    const text = what === 'link' ? link : code
    if (!text) return
    void navigator.clipboard?.writeText(text).then(() => { setCopied(what); window.setTimeout(() => setCopied(null), 2000) })
  }
  return (
    <div className="lg-code" data-material="well">
      <span className="lg-code-text"><span>Room code</span><b>{code ?? '…'}</b></span>
      <IconAct label={copied === 'link' ? 'Copied' : 'Copy invite link'} disabled={!code} onClick={() => copy('link')}>{copied === 'link' ? <CheckIcon /> : <LinkIcon />}</IconAct>
      <IconAct label={copied === 'code' ? 'Copied' : 'Copy code'} disabled={!code} onClick={() => copy('code')}>{copied === 'code' ? <CheckIcon /> : <CloneIcon />}</IconAct>
    </div>
  )
}

/** The absolute address of the join page for a code: this app's address with `#/lounge/<code>`. */
export function inviteLink(code: string, page: Pick<Location, 'origin' | 'pathname' | 'search'> = location): string {
  return `${page.origin}${page.pathname}${page.search}#/lounge/${encodeURIComponent(code)}`
}
