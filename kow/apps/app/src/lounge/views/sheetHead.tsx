import { createContext, useContext, useLayoutEffect, useRef, type ReactNode } from 'react'
import { BackIcon } from '@kow/shared'
import { joinErrorText } from '../roster'
import { useLoungeSession } from '../session'
import { useLounge } from '../useLounge'

/** What a view puts in the phone drawer's header: its title, a Back arrow for a sub-view, and Settings for the host. */
export interface SheetHead { title: string; back?: () => void; settings?: () => void }

/** Set by the phone drawer (LoungeWidget): a view then hands its header to the drawer instead of drawing its own. */
export const SheetHeadContext = createContext<((head: SheetHead) => void) | null>(null)

/** Hands the header to the phone drawer, when there is one. True when it did, so the view draws no header of its own. */
export function useSheetHead(head: SheetHead): boolean {
  const set = useContext(SheetHeadContext)
  // The callbacks change on every render; the drawer gets stable ones that call the latest, so this runs only when the
  // title or the set of buttons changes.
  const latest = useRef(head)
  useLayoutEffect(() => { latest.current = head })
  const { title } = head
  const hasBack = !!head.back
  const hasSettings = !!head.settings
  useLayoutEffect(() => {
    set?.({
      title,
      back: hasBack ? () => latest.current.back?.() : undefined,
      settings: hasSettings ? () => latest.current.settings?.() : undefined,
    })
  }, [set, title, hasBack, hasSettings])
  return !!set
}

export function Head({ title, onBack, children }: { title: string; onBack?: () => void; children?: ReactNode }) {
  const inSheet = useSheetHead({ title, back: onBack })
  if (inSheet) return null
  return (
    <header className="lg-head">
      {onBack && <button type="button" className="icon-btn lg-back" aria-label="Back" onClick={onBack}><BackIcon /></button>}
      <h2>{title}</h2>
      {children}
    </header>
  )
}

/* ---- not in a room ---- */

export function Joining() {
  const lounge = useLounge()
  const session = useLoungeSession()
  const failed = lounge?.error
  return (
    <section className="lg-view" aria-label="Joining">
      <Head title="Lounge Room" />
      <p className="lg-note" role="status">{failed ? joinErrorText(failed) : lounge?.pending ? 'Asking the host…' : 'Joining…'}</p>
      <div className="lg-actions"><button type="button" className="btn" onClick={session.exit}>{failed ? 'Back' : 'Cancel'}</button></div>
    </section>
  )
}
