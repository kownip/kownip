import {
  useEffect,
  useId,
  useRef,
  type KeyboardEvent,
  type ReactNode,
} from 'react'
import { createPortal } from 'react-dom'
import { CloseIcon } from './icons'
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
  /** A layer rendered over the panel, outside the scrolling body (the remove confirmation). */
  overlay?: ReactNode
  className?: string
}

/** A glass panel on the right. Escape and the backdrop close it; focus goes in on open and back
    to whatever opened it on close. */
export function Drawer({ title, onClose, children, overlay, className }: DrawerProps) {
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
        className={`drawer libs${className ? ` ${className}` : ''}`}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <header className="drawer-head">
          <h2 id={titleId}>{title}</h2>
          <button type="button" className="icon-btn drawer-close" aria-label="Close" onClick={() => close.current()}>
            <CloseIcon />
          </button>
        </header>
        <div className="drawer-body">{children}</div>
        {overlay}
      </div>
    </>,
    document.body,
  )
}

interface ConfirmDialogProps {
  title: string
  children: ReactNode
  confirmLabel: string
  onConfirm: () => void
  onCancel: () => void
}

/** A small centred dialog over the drawer, with Cancel first and the destructive action last. */
export function ConfirmDialog({ title, children, confirmLabel, onConfirm, onCancel }: ConfirmDialogProps) {
  const cancel = useRef<HTMLButtonElement>(null)
  const confirm = useRef<HTMLButtonElement>(null)
  const titleId = useId()
  const bodyId = useId()
  const returnTo = useRef<HTMLElement | null>(null)
  const cancelNow = useRef(onCancel)

  useEffect(() => {
    cancelNow.current = onCancel
  })

  useEffect(() => {
    const active = document.activeElement
    returnTo.current = active instanceof HTMLElement ? active : null
    cancel.current?.focus()
    return () => {
      const back = returnTo.current
      if (back?.isConnected) back.focus()
    }
  }, [])

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    // The drawer listens for Escape and Tab as well; this dialog owns them while it is open.
    e.stopPropagation()
    if (e.key === 'Escape') {
      e.preventDefault()
      cancelNow.current()
      return
    }
    if (e.key !== 'Tab') return
    if (e.shiftKey && document.activeElement === cancel.current) {
      e.preventDefault()
      confirm.current?.focus()
    } else if (!e.shiftKey && document.activeElement === confirm.current) {
      e.preventDefault()
      cancel.current?.focus()
    }
  }

  return (
    <div className="confirm-layer">
      <div className="confirm-backdrop" aria-hidden="true" onClick={() => cancelNow.current()} />
      {/* The alert dialog owns Escape and Tab while it is open. */}
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions */}
      <div
        className="confirm"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={bodyId}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <h2 id={titleId}>{title}</h2>
        <p id={bodyId}>{children}</p>
        <div className="confirm-actions">
          <button ref={cancel} type="button" className="btn" data-autofocus onClick={() => cancelNow.current()}>
            Cancel
          </button>
          <button ref={confirm} type="button" className="btn danger" onClick={onConfirm}>
            {confirmLabel}
          </button>
        </div>
      </div>
    </div>
  )
}
