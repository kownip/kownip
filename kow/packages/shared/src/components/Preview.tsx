import { useId, useRef, type ReactNode, type RefObject } from 'react'
import { createPortal } from 'react-dom'
import { CloseIcon } from '../icons'
import { ModalLayer, useOverlayRoot } from './ModalLayer'
import './Preview.css'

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
    as a sample beside the controls that change it. It is a native modal dialog: the page behind is inert and focus stays
    inside. Escape, the close button and the backdrop close it; focus goes in on open and back to the opener on close.
    Use `Drawer` for a form that fits in a side panel. */
export function Preview({ title, onClose, children, actions, className, container }: PreviewProps) {
  const panel = useRef<HTMLDivElement>(null)
  const titleId = useId()
  const root = useOverlayRoot()

  return createPortal(
    <ModalLayer
      className="preview-layer"
      labelledBy={titleId}
      onClose={onClose}
      initialFocus={() => panel.current?.querySelector<HTMLElement>('[data-autofocus]') ?? panel.current}
    >
      {/* The backdrop is a pointer shortcut; Escape and the close button are the keyboard paths. */}
      <div className="preview-backdrop" aria-hidden="true" onClick={onClose} />
      <div
        ref={panel}
        className={`preview${className ? ` ${className}` : ''}`}
        tabIndex={-1}
        data-material="sheet"
      >
        <header className="preview-head">
          <h2 id={titleId}>{title}</h2>
          <div className="preview-actions">
            {actions}
            <button type="button" className="icon-btn preview-close" aria-label="Close" onClick={onClose}>
              <CloseIcon />
            </button>
          </div>
        </header>
        <div className="preview-body">{children}</div>
      </div>
    </ModalLayer>,
    container?.current ?? root,
  )
}
