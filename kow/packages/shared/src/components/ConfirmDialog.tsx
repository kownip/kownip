import { useEffect, useId, useRef, type KeyboardEvent, type ReactNode, type RefObject } from 'react'
import { createPortal } from 'react-dom'
import './ConfirmDialog.css'

export interface ConfirmDialogProps {
  title: string
  children: ReactNode
  confirmLabel: string
  onConfirm: () => void
  onCancel: () => void
  /** "page" portals over the whole viewport; "drawer" (the default) sits inside the panel. */
  layer?: 'drawer' | 'page'
  /** "danger" for a destructive confirm (the red button); "default" (the primary button) otherwise. */
  tone?: 'default' | 'danger'
  /** Disables both buttons and shows progress on the confirm label while requests run. */
  pending?: boolean
  /** The confirm label while pending; defaults to the label followed by an ellipsis. */
  pendingLabel?: string
  /** Keeps the confirm button (and Enter) inert until a second confirmation is given. */
  confirmDisabled?: boolean
  /** Where focus goes when the opener is no longer in the page as the dialog closes. */
  returnFocus?: RefObject<HTMLElement | null>
}

/** A small centred dialog over the page or the drawer, with Cancel first and the confirm action last. Enter confirms and
    Escape cancels while focus is on the dialog itself, which is where it opens.
    Block content is allowed (a list of names), so the body is a div, not a p. */
export function ConfirmDialog({
  title,
  children,
  confirmLabel,
  onConfirm,
  onCancel,
  layer = 'drawer',
  tone = 'default',
  pending = false,
  pendingLabel,
  confirmDisabled = false,
  returnFocus,
}: ConfirmDialogProps) {
  const dialog = useRef<HTMLDivElement>(null)
  const cancel = useRef<HTMLButtonElement>(null)
  const confirm = useRef<HTMLButtonElement>(null)
  const titleId = useId()
  const bodyId = useId()
  const returnTo = useRef<HTMLElement | null>(null)
  const cancelNow = useRef(onCancel)
  const onConfirmNow = useRef(onConfirm)
  const fallbackTo = useRef(returnFocus)

  useEffect(() => {
    cancelNow.current = onCancel
    onConfirmNow.current = onConfirm
    fallbackTo.current = returnFocus
  })

  useEffect(() => {
    const active = document.activeElement
    returnTo.current = active instanceof HTMLElement ? active : null
    // Focus rests on the dialog, not on Cancel: Enter then means yes and Escape means no, and a button the
    // person Tabs to still does its own thing on Enter.
    dialog.current?.focus()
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
    if (e.key === 'Enter') {
      if (!pending && !confirmDisabled && e.target === dialog.current) {
        e.preventDefault()
        onConfirmNow.current()
      }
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
        data-material="sheet"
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
            className={`btn${tone === 'danger' ? ' danger' : ' primary'}`}
            disabled={pending || confirmDisabled}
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
