import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { ConfirmDialog, PowerIcon, SignOutIcon } from '@kow/shared'
import { leaveHandover } from '../roster'
import { useWatchTogetherSession } from '../session'
import { useWatchTogether } from '../useWatchTogether'
import { IconAct } from './NowPlaying'

export type ExitAsk = 'leave' | 'end'

/** Leave and End for this person. The host must confirm before ending, and before leaving when someone else becomes host
    (`heir`). `done` runs after either (the panel closes). */
export function useExit(done: () => void) {
  const watchTogether = useWatchTogether()!
  const session = useWatchTogetherSession()
  const { imHost, heir } = leaveHandover(watchTogether.room!, watchTogether.members, watchTogether.memberId)
  const leave = () => { watchTogether.send({ t: 'leave' }); session.exit(); done() }
  const end = () => { watchTogether.send({ t: 'end' }); done() }
  return { imHost, heir, leave, end }
}

/** Leave and End (host only). `form` is the panel's single Leave icon button (whose confirmation lets a host cancel,
    leave, or end the room), or the page's full-width buttons. The page asks in a dialog (Leave only when someone else
    becomes host). The panel calls `onAsk`, and its bottom row changes to `ExitConfirm`. `focus` puts focus back on the
    Leave button after Cancel. */
export function RoomExit({ done, form, onAsk, focus }: { done: () => void; form: 'icons' | 'buttons'; onAsk?: () => void; focus?: boolean }) {
  const { imHost, heir, leave, end } = useExit(done)
  const [confirm, setConfirm] = useState(false)
  const [confirmEnd, setConfirmEnd] = useState(false)
  const leaveRef = useRef<HTMLButtonElement>(null)
  const endRef = useRef<HTMLButtonElement>(null)
  useEffect(() => { if (focus) leaveRef.current?.focus() }, [focus])
  // The panel asks everyone before leaving. The page asks only the host who hands over the room.
  const askLeave = () => (onAsk ? onAsk() : heir ? setConfirm(true) : leave())
  const askEnd = () => setConfirmEnd(true)
  return (
    <>
      {form === 'icons' ? (
        <IconAct ref={leaveRef} label="Leave room" onClick={askLeave}><SignOutIcon /></IconAct>
      ) : (
        <div className="wtp-exit">
          <button ref={leaveRef} type="button" className="btn wtp-wide" data-material="control" onClick={askLeave}><SignOutIcon />Leave room</button>
          {imHost && <button ref={endRef} type="button" className="btn wtp-wide wtp-danger" data-material="control" onClick={askEnd}><PowerIcon />End room</button>}
        </div>
      )}
      {confirmEnd && (
        <ConfirmDialog layer="page" title="End the room?" confirmLabel="End room" tone="danger" returnFocus={endRef}
          onCancel={() => setConfirmEnd(false)} onConfirm={() => { setConfirmEnd(false); end() }}>
          The room ends for everyone.
        </ConfirmDialog>
      )}
      {confirm && (
        <ConfirmDialog layer="page" title="Leave the room?" confirmLabel="Leave room" tone="danger" returnFocus={leaveRef}
          onCancel={() => setConfirm(false)} onConfirm={() => { setConfirm(false); leave() }}>
          You are the host. {heir?.name} becomes the host when you leave.
        </ConfirmDialog>
      )}
    </>
  )
}

/** The panel's bottom row while confirming exit: for a guest, Cancel or Leave; for the host, Cancel, Leave, or End room.
    Focus starts on Cancel. Esc or Cancel goes back. */
export function ExitConfirm({ imHost, heir, onCancel, onLeave, onEnd }: { imHost: boolean; heir?: string; onCancel: () => void; onLeave: () => void; onEnd: () => void }) {
  const row = useRef<HTMLDivElement>(null)
  const cancel = useRef<HTMLButtonElement>(null)
  const latest = useRef(onCancel)
  useLayoutEffect(() => { latest.current = onCancel })
  useEffect(() => {
    cancel.current?.focus()
    const el = row.current
    const esc = (e: KeyboardEvent) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); latest.current() } }
    el?.addEventListener('keydown', esc)
    return () => el?.removeEventListener('keydown', esc)
  }, [])
  return (
    <div ref={row} className={imHost ? 'wt-bar wt-ask wt-ask--host' : 'wt-bar wt-ask'} role="group" aria-label="Leave the room" data-own-escape="">
      <span className="wt-ask-text">{imHost ? (heir ? `${heir} becomes host if you leave.` : 'Leave or end the room?') : 'Leave the room?'}</span>
      <div className="wt-ask-actions">
        <button ref={cancel} type="button" className="btn wt-ask-btn" data-material="control" onClick={onCancel}>Cancel</button>
        {imHost ? (
          <>
            <button type="button" className="btn wt-ask-btn" data-material="control" onClick={onLeave}><SignOutIcon />Leave</button>
            <button type="button" className="btn danger wt-ask-btn" onClick={onEnd}><PowerIcon />End room</button>
          </>
        ) : (
          <button type="button" className="btn danger wt-ask-btn" onClick={onLeave}><SignOutIcon />Leave</button>
        )}
      </div>
    </div>
  )
}
