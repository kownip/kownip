import { useId, useRef, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { CloseIcon } from '../icons'
import { ModalLayer, useOverlayRoot } from './ModalLayer'
import './Drawer.css'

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

/** A glass panel on the right, or with `variant="modal"` a wide one in the middle. It is a native modal dialog: the page
    behind is inert and focus stays inside. Escape and the backdrop close it; focus goes in on open and back to whatever
    opened it on close. */
export function Drawer({ title, onClose, children, className, variant = 'side', footer }: DrawerProps) {
  const panel = useRef<HTMLDivElement>(null)
  const titleId = useId()
  const root = useOverlayRoot()

  return createPortal(
    <ModalLayer
      className="drawer-layer"
      labelledBy={titleId}
      onClose={onClose}
      initialFocus={() => panel.current?.querySelector<HTMLElement>('[data-autofocus]') ?? panel.current}
    >
      {/* The backdrop is a pointer shortcut; Escape and the close button are the keyboard paths. */}
      <div className="drawer-backdrop" aria-hidden="true" onClick={onClose} />
      <div
        ref={panel}
        className={`drawer list-page${variant === 'modal' ? ' drawer-modal' : ''}${className ? ` ${className}` : ''}`}
        tabIndex={-1}
        data-material="sheet"
      >
        <header className="drawer-head">
          <h2 id={titleId}>{title}</h2>
          <button type="button" className="icon-btn drawer-close" aria-label="Close" onClick={onClose}>
            <CloseIcon />
          </button>
        </header>
        <div className="drawer-body">{children}</div>
        {footer && <footer className="drawer-foot">{footer}</footer>}
      </div>
    </ModalLayer>,
    root,
  )
}
