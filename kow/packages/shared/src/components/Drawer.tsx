import {
  useEffect,
  useId,
  useRef,
  type KeyboardEvent,
  type ReactNode,
} from 'react'
import { createPortal } from 'react-dom'
import { CloseIcon } from '../icons'
import './Drawer.css'

const FOCUSABLE =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

function focusables(root: HTMLElement | null): HTMLElement[] {
  return Array.from(root?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? [])
}

interface DrawerProps {
  title: string
  onClose: () => void
  children: ReactNode
  className?: string
  /** "side" (the default) is a panel on the right; "modal" is a wide panel in the middle of the window. */
  variant?: 'side' | 'modal'
  /** Buttons pinned under the scrolling body (for example Cancel and Save). */
  footer?: ReactNode
}

/** A glass panel on the right, or with `variant="modal"` a wide one in the middle. Escape and the backdrop
    close it; focus goes in on open and back to whatever opened it on close. */
export function Drawer({ title, onClose, children, className, variant = 'side', footer }: DrawerProps) {
  const panel = useRef<HTMLDivElement>(null)
  const returnTo = useRef<HTMLElement | null>(null)
  const close = useRef(onClose)
  const titleId = useId()

  useEffect(() => {
    close.current = onClose
  })

  useEffect(() => {
    const active = document.activeElement
    returnTo.current = active instanceof HTMLElement ? active : null
    const target = panel.current?.querySelector<HTMLElement>('[data-autofocus]') ?? panel.current
    target?.focus()
    return () => {
      const back = returnTo.current
      if (back?.isConnected) back.focus()
    }
  }, [])

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    // A drawer over a drawer is a child in the React tree: keep its keys from reaching the one below.
    if (e.key === 'Escape' || e.key === 'Tab') e.stopPropagation()
    if (e.key === 'Escape') {
      e.preventDefault()
      close.current()
      return
    }
    if (e.key !== 'Tab') return
    const items = focusables(panel.current)
    const first = items[0]
    const last = items[items.length - 1]
    if (!first || !last) return
    const inside = panel.current?.contains(document.activeElement) ?? false
    if (e.shiftKey && (!inside || document.activeElement === first)) {
      e.preventDefault()
      last.focus()
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault()
      first.focus()
    }
  }

  return createPortal(
    <>
      {/* The backdrop is a pointer shortcut; Escape and the close button are the keyboard paths. */}
      <div className="drawer-backdrop" aria-hidden="true" onClick={() => close.current()} />
      {/* The dialog gets the key handling itself: Escape closes, Tab wraps inside. */}
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions */}
      <div
        ref={panel}
        className={`drawer list-page${variant === 'modal' ? ' drawer-modal' : ''}${className ? ` ${className}` : ''}`}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        data-material="sheet"
        onKeyDown={onKeyDown}
      >
        <header className="drawer-head">
          <h2 id={titleId}>{title}</h2>
          <button type="button" className="icon-btn drawer-close" aria-label="Close" onClick={() => close.current()}>
            <CloseIcon />
          </button>
        </header>
        <div className="drawer-body">{children}</div>
        {footer && <footer className="drawer-foot">{footer}</footer>}
      </div>
    </>,
    document.body,
  )
}
