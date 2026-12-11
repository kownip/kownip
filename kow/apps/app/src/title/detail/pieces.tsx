import { useEffect, useRef, type ReactNode } from 'react'
import { InfoIcon, PlayIcon } from '@kow/shared'
import { isPartial, type Progress } from '../playback'
import { left } from './model'

/* ---- pieces ---- */

/** A round icon button: quiet at rest, glass on hover, with a tip that is drawn outside any scroller. */
export function IconBtn({ label, onClick, pressed, children }: { label: string; onClick: () => void; pressed?: boolean; children: ReactNode }) {
  return (
    <button type="button" className="td-ibtn quiet" data-material="control" data-tip={label} aria-label={label} aria-pressed={pressed} onClick={onClick}>{children}</button>
  )
}

/** The one tooltip for every `data-tip` on the page; fixed, so a scroller's clipping never cuts it. */
export function Tip() {
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const el = ref.current!
    const show = (t: EventTarget | null) => {
      const host = t instanceof Element ? t.closest<HTMLElement>('[data-tip]') : null
      if (!host) { el.hidden = true; return }
      const r = host.getBoundingClientRect()
      el.textContent = host.dataset.tip!
      el.hidden = false
      el.style.left = `${Math.min(Math.max(8, r.left + r.width / 2 - el.offsetWidth / 2), innerWidth - el.offsetWidth - 8)}px`
      el.style.top = `${r.bottom + 8}px`
    }
    const over = (e: Event) => show(e.target)
    const hide = () => { el.hidden = true }
    document.addEventListener('pointerover', over)
    document.addEventListener('focusin', over)
    document.addEventListener('pointerdown', hide)
    document.addEventListener('focusout', hide)
    addEventListener('scroll', hide, true)
    return () => {
      document.removeEventListener('pointerover', over)
      document.removeEventListener('focusin', over)
      document.removeEventListener('pointerdown', hide)
      document.removeEventListener('focusout', hide)
      removeEventListener('scroll', hide, true)
    }
  }, [])
  return <div ref={ref} className="td-tip" role="tooltip" data-material="tip" hidden />
}

/** The episode row's filled action: the time left sits beside it when the item is part way through. */
export function PlayBtn({ label, progress, onClick }: { label: string; progress?: Progress | null; onClick: () => void }) {
  const remaining = isPartial(progress) ? left(progress) : undefined
  // The name is set on the button, so it still says what it plays when a narrow row folds the words away.
  return (
    <button type="button" className="btn primary td-primary" aria-label={remaining ? `${label}, ${remaining}` : label} onClick={onClick}>
      <PlayIcon filled /><span className="td-plbl">{label}</span>{remaining && <span className="td-left">{remaining}</span>}
    </button>
  )
}

/** The button at the end of a selected row's foot that opens the episode details. */
export function DetailsBtn({ label, onClick }: { label: string; onClick: () => void }) {
  return <button type="button" className="td-ibtn td-details quiet" data-material="control" aria-label={`Details for ${label}`} aria-haspopup="dialog" onClick={onClick}><InfoIcon /><span>Details</span></button>
}
