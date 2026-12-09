import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { ConfirmDialog, PowerIcon, SignOutIcon } from '@kow/shared'
import { leaveHandover } from '../roster'
import { useLoungeSession } from '../session'
import { useLounge } from '../useLounge'
import { IconAct } from './NowPlaying'

export type ExitAsk = 'leave' | 'end'

/** Leave and End for this person. The host must confirm before ending, and before leaving when someone else becomes host
    (`heir`). `done` runs after either (the panel closes). */
export function useExit(done: () => void) {
  const lounge = useLounge()!
  const session = useLoungeSession()
  const { imHost, heir } = leaveHandover(lounge.room!, lounge.members, lounge.memberId)
  const leave = () => { lounge.send({ t: 'leave' }); session.exit(); done() }
  const end = () => { lounge.send({ t: 'end' }); done() }
  return { imHost, heir, leave, end }
}

/** Leave and End (host only). `form` is the panel's icon buttons or the page's full-width buttons. The page asks in a
    dialog (Leave only when someone else becomes host). The panel calls `onAsk`, and its bottom row changes to the
    question (ExitConfirm). `focus` puts focus back on the
    button that asked, after Cancel. */
export function RoomExit({ done, form, onAsk, focus }: { done: () => void; form: 'icons' | 'buttons'; onAsk?: (ask: ExitAsk) => void; focus?: ExitAsk }) {
  const { imHost, heir, leave, end } = useExit(done)
  const [confirm, setConfirm] = useState(false)
  const [confirmEnd, setConfirmEnd] = useState(false)
  const leaveRef = useRef<HTMLButtonElement>(null)
  const endRef = useRef<HTMLButtonElement>(null)
  useEffect(() => { (focus === 'end' ? endRef : focus === 'leave' ? leaveRef : null)?.current?.focus() }, [focus])
  // The panel asks everyone before leaving. The page asks only the host who hands over the room.
  const askLeave = () => (onAsk ? onAsk('leave') : heir ? setConfirm(true) : leave())
  const askEnd = () => (onAsk ? onAsk('end') : setConfirmEnd(true))
  return (
    <>
      {form === 'icons' ? (
        <>
          <IconAct ref={leaveRef} label="Leave room" onClick={askLeave}><SignOutIcon /></IconAct>
          {imHost && <IconAct ref={endRef} label="End room" tone="danger" onClick={askEnd}><PowerIcon /></IconAct>}
        </>
      ) : (
        <div className="lgp-exit">
          <button ref={leaveRef} type="button" className="btn lgp-wide" data-material="control" onClick={askLeave}><SignOutIcon />Leave room</button>
          {imHost && <button ref={endRef} type="button" className="btn lgp-wide lgp-danger" data-material="control" onClick={askEnd}><PowerIcon />End room</button>}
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

/** The panel's bottom row while it asks to end or leave: the question, Cancel and the red confirm button, in place of the
    row's buttons (the same swap as "Join with code"). Focus starts on Cancel. Esc or Cancel goes back. */
export function ExitConfirm({ ask, heir, onCancel, onConfirm }: { ask: ExitAsk; heir?: string; onCancel: () => void; onConfirm: () => void }) {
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
  const end = ask === 'end'
  return (
    <div ref={row} className="lg-bar lg-ask" role="group" aria-label={end ? 'End the room' : 'Leave the room'} data-own-escape="">
      <span className="lg-ask-text">{end ? 'End for everyone?' : heir ? `Leave? ${heir} becomes host.` : 'Leave the room?'}</span>
      <button ref={cancel} type="button" className="btn lg-ask-btn" data-material="control" onClick={onCancel}>Cancel</button>
      <button type="button" className="btn danger lg-ask-btn" onClick={onConfirm}>{end ? <><PowerIcon />End room</> : <><SignOutIcon />Leave</>}</button>
    </div>
  )
}
