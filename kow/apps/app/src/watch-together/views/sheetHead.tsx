import { createContext, useContext, useLayoutEffect, useRef, type ReactNode } from 'react'
import { BackIcon } from '@kow/shared'
import { joinErrorText } from '../roster'
import { useWatchTogetherSession } from '../session'
import { useWatchTogether } from '../useWatchTogether'

/** What a view puts in the phone drawer's header: its title, a Back arrow for a sub-view, and Settings for the host. */
export interface SheetHead { title: string; back?: () => void; settings?: () => void }

/** Set by the phone drawer (WatchTogetherWidget): a view then hands its header to the drawer instead of drawing its own. */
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
    <header className="wt-head">
      {onBack && <button type="button" className="icon-btn wt-back" aria-label="Back" onClick={onBack}><BackIcon /></button>}
      <h2>{title}</h2>
      {children}
    </header>
  )
}

/* ---- not in a room ---- */

export function Joining() {
  const watchTogether = useWatchTogether()
  const session = useWatchTogetherSession()
  const failed = watchTogether?.error
  return (
    <section className="wt-view" aria-label="Joining">
      <Head title="Room" />
      <p className="wt-note" role="status">{failed ? joinErrorText(failed) : watchTogether?.pending ? 'Asking the host…' : 'Joining…'}</p>
      <div className="wt-actions"><button type="button" className="btn" onClick={session.exit}>{failed ? 'Back' : 'Cancel'}</button></div>
    </section>
  )
}
