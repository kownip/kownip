import { useEffect, useId, useRef, type KeyboardEvent, type ReactNode, type RefObject } from 'react'
import { createPortal } from 'react-dom'
import { CloseIcon } from '../icons'
import './Preview.css'

const FOCUSABLE =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

interface PreviewProps {
  title: string
  onClose: () => void
  /** What the preview shows, usually a picture or a sample beside the controls that change it. */
  children: ReactNode
  /** Controls for the header's right end, beside the close button (e.g. a switch for a setting about this preview). */
  actions?: ReactNode
  className?: string
  /** Keep the preview inside an element that may enter fullscreen. */
  container?: RefObject<HTMLElement | null>
}

/** A large panel over the page that takes most of the screen, like an image preview: for content that needs room, such
    as a sample beside the controls that change it. Escape, the close button and the backdrop close it; focus goes in on
    open and back to the opener on close. Use `Drawer` for a form that fits in a side panel. */
export function Preview({ title, onClose, children, actions, className, container }: PreviewProps) {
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
    const items = Array.from(panel.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? [])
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
      <div className="preview-backdrop" aria-hidden="true" onClick={() => close.current()} />
      {/* The dialog gets the key handling itself: Escape closes, Tab wraps inside. */}
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions */}
      <div
        ref={panel}
        className={`preview${className ? ` ${className}` : ''}`}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        data-material="sheet"
        onKeyDown={onKeyDown}
      >
        <header className="preview-head">
          <h2 id={titleId}>{title}</h2>
          <div className="preview-actions">
            {actions}
            <button type="button" className="icon-btn preview-close" aria-label="Close" onClick={() => close.current()}>
              <CloseIcon />
            </button>
          </div>
        </header>
        <div className="preview-body">{children}</div>
      </div>
    </>,
    container?.current ?? document.body,
  )
}
