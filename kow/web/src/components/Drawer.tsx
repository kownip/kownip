import {
  useEffect,
  useId,
  useRef,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from 'react'
import { createPortal } from 'react-dom'
import { CloseIcon } from './icons'
import './Drawer.css'
import './ListPage.css'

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
        className={`drawer list-page${className ? ` ${className}` : ''}`}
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
  /** "page" portals over the whole viewport; "drawer" (the default) sits inside the panel. */
  layer?: 'drawer' | 'page'
  /** Disables both buttons and shows progress on the confirm label while requests run. */
  pending?: boolean
  /** The confirm label while pending; defaults to the label followed by an ellipsis. */
  pendingLabel?: string
  /** Where focus goes when the opener is no longer in the page as the dialog closes. */
  returnFocus?: RefObject<HTMLElement | null>
}

/** A small centred dialog over the page or the drawer, with Cancel first and the destructive
    action last. Block content is allowed (a list of names), so the body is a div, not a p. */
export function ConfirmDialog({
  title,
  children,
  confirmLabel,
  onConfirm,
  onCancel,
  layer = 'drawer',
  pending = false,
  pendingLabel,
  returnFocus,
}: ConfirmDialogProps) {
  const dialog = useRef<HTMLDivElement>(null)
  const cancel = useRef<HTMLButtonElement>(null)
  const confirm = useRef<HTMLButtonElement>(null)
  const titleId = useId()
  const bodyId = useId()
  const returnTo = useRef<HTMLElement | null>(null)
  const cancelNow = useRef(onCancel)
  const fallbackTo = useRef(returnFocus)

  useEffect(() => {
    cancelNow.current = onCancel
    fallbackTo.current = returnFocus
  })

  useEffect(() => {
    const active = document.activeElement
    returnTo.current = active instanceof HTMLElement ? active : null
    cancel.current?.focus()
    return () => {
      const back = returnTo.current
      // The opener can be gone by the time the dialog closes: a bulk remove clears the selection,
      // and the toolbar button that opened the dialog unmounts with it. Fall back then.
      if (back?.isConnected) back.focus()
      else fallbackTo.current?.current?.focus()
    }
  }, [])

  // Once the requests start, both buttons are disabled; the dialog itself takes focus so Tab and
  // Escape still belong to it rather than to the page behind.
  useEffect(() => {
    if (pending) dialog.current?.focus()
  }, [pending])

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    // The drawer listens for Escape and Tab as well; this dialog owns them while it is open.
    e.stopPropagation()
    if (e.key === 'Escape') {
      e.preventDefault()
      if (!pending) cancelNow.current()
      return
    }
    if (e.key !== 'Tab') return
    if (pending) {
      e.preventDefault()
      dialog.current?.focus()
      return
    }
    // Focus can be on the dialog itself, not only on one of its buttons: the pending state moves
    // it there, and it stays there when the requests settle. Handle that case in both directions,
    // or Shift+Tab escapes to the page behind.
    const active = document.activeElement
    if (e.shiftKey) {
      if (active === cancel.current || active === dialog.current) {
        e.preventDefault()
        confirm.current?.focus()
      }
    } else if (active === confirm.current || active === dialog.current) {
      e.preventDefault()
      const first = cancel.current?.disabled ? confirm.current : cancel.current
      first?.focus()
    }
  }

  const content = (
    <div className={`confirm-layer${layer === 'page' ? ' page' : ''}`}>
      <div className="confirm-backdrop" aria-hidden="true" onClick={() => { if (!pending) cancelNow.current() }} />
      {/* The alert dialog owns Escape and Tab while it is open. */}
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions */}
      <div
        ref={dialog}
        className="confirm"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={bodyId}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <h2 id={titleId}>{title}</h2>
        <div className="confirm-body" id={bodyId}>{children}</div>
        <div className="confirm-actions">
          <button
            ref={cancel}
            type="button"
            className="btn"
            data-autofocus
            disabled={pending}
            onClick={() => cancelNow.current()}
          >
            Cancel
          </button>
          <button
            ref={confirm}
            type="button"
            className="btn danger"
            disabled={pending}
            aria-busy={pending || undefined}
            onClick={onConfirm}
          >
            {pending ? pendingLabel ?? `${confirmLabel}…` : confirmLabel}
          </button>
        </div>
      </div>
    </div>
  )

  return layer === 'page' ? createPortal(content, document.body) : content
}
