import { useState } from 'react'
import { AddIcon, Avatar, CheckIcon, CloneIcon, ConfirmDialog, LinkIcon, SearchIcon, TextInput } from '@kow/shared'
import { useCurrentWatchTogetherRoom, useInvitable, type WatchTogetherInvitable } from '../../queries/watchTogether'
import { isHostLike, findMe } from '../roster'
import { useWatchTogetherSession } from '../session'
import { useWatchTogether } from '../useWatchTogether'
import { Head } from './sheetHead'
import { IconAct } from './NowPlaying'

/* ---- invite ---- */

export function InviteView({ onBack }: { onBack: () => void }) {
  return (
    <section className="wt-view" aria-label="Invite">
      <Head title="Invite" onBack={onBack} />
      <InviteBody />
    </section>
  )
}

/** Find people to invite (the host or acting host; moss refuses anyone else), then the code with Copy invite link and
    Copy code. A guest sees the field turned off, and shares the link or the code. */
export function InviteBody() {
  const watchTogether = useWatchTogether()!
  const session = useWatchTogetherSession()
  const id = session.entered?.id
  const room = watchTogether.room!
  const like = isHostLike(room, findMe(watchTogether.members, watchTogether.memberId))
  const [find, setFind] = useState('')
  const [sent, setSent] = useState<string[]>([])
  const [ask, setAsk] = useState<WatchTogetherInvitable | null>(null)
  // Only the host or acting host gets the people to invite.
  const people = useInvitable(like ? id : undefined)
  const shown = (people.data ?? []).filter((u) => u.name.toLowerCase().includes(find.trim().toLowerCase()))
  const uninvite = (u: WatchTogetherInvitable) => {
    watchTogether.send({ t: 'uninvite', user_id: u.id })
    setSent((list) => list.filter((id) => id !== u.id))
  }
  const invite = (u: WatchTogetherInvitable, share: boolean) => {
    watchTogether.send({ t: 'invite', user_ids: [u.id] })
    if (share) watchTogether.send({ t: 'share', user_ids: [u.id] })
    setSent((list) => [...list, u.id])
    setAsk(null)
  }
  return (
    <>
      <div className="wt-find">
        <SearchIcon />
        <TextInput aria-label="Find people to invite" placeholder={like ? 'Find people to invite' : 'Only the host can invite people'} disabled={!like}
          value={find} autoComplete="off" onChange={(e) => setFind(e.target.value)} />
      </div>
      {like && (
        <>
          <ul className="wt-people" aria-label="People">
            {shown.map((u) => {
              const on = sent.includes(u.id)
              return (
                <li key={u.id} className="wt-person" data-sent={on || undefined}>
                  <span className="wt-avatar"><Avatar name={u.name} /></span>
                  <span className="wt-main">
                    <b>{u.name}</b>
                    {on ? <span>Invited</span> : !u.own_access && <span className="wt-person-warn">Can't open this title</span>}
                  </span>
                  <button type="button" className="icon-btn wt-join" data-material="control" data-on={on || undefined}
                    aria-label={on ? `Uninvite ${u.name}` : `Invite ${u.name}`} title={on ? 'Uninvite' : 'Invite'}
                    onClick={() => (on ? uninvite(u) : u.own_access ? invite(u, false) : setAsk(u))}>{on ? <CheckIcon /> : <AddIcon />}</button>
                </li>
              )
            })}
          </ul>
          {people.isSuccess && shown.length === 0 && <p className="wt-note">No one to invite.</p>}
          {people.isError && <p className="wt-note" role="alert">Could not load the people.</p>}
        </>
      )}
      <h3 className="wt-sub">Share</h3>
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
  const code = useCurrentWatchTogetherRoom().data?.code
  const [copied, setCopied] = useState<'link' | 'code' | null>(null)
  const link = code ? inviteLink(code) : ''
  const copy = (what: 'link' | 'code') => {
    const text = what === 'link' ? link : code
    if (!text) return
    void navigator.clipboard?.writeText(text).then(() => { setCopied(what); window.setTimeout(() => setCopied(null), 2000) })
  }
  return (
    <div className="wt-code" data-material="well">
      <span className="wt-code-text"><span>Room code</span><b>{code ?? '…'}</b></span>
      <IconAct label={copied === 'link' ? 'Copied' : 'Copy invite link'} disabled={!code} onClick={() => copy('link')}>{copied === 'link' ? <CheckIcon /> : <LinkIcon />}</IconAct>
      <IconAct label={copied === 'code' ? 'Copied' : 'Copy code'} disabled={!code} onClick={() => copy('code')}>{copied === 'code' ? <CheckIcon /> : <CloneIcon />}</IconAct>
    </div>
  )
}

/** The absolute address of the join page for a code: this app's address with `#/watch-together/<code>`. */
export function inviteLink(code: string, page: Pick<Location, 'origin' | 'pathname' | 'search'> = location): string {
  return `${page.origin}${page.pathname}${page.search}#/watch-together/${encodeURIComponent(code)}`
}
