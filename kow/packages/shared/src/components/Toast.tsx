import type { ReactNode } from 'react'
import './Toast.css'

export interface ToastAction {
  label: string
  onClick: () => void
}

export interface ToastProps {
  message: ReactNode
  /** One button after the message, such as "Details". */
  action?: ToastAction
  /** True while the pointer or focus is on the toast: it then stays until both leave. */
  onHold?: (held: boolean) => void
}

export function Toast({ message, action, onHold }: ToastProps) {
  return (
    <div
      className="toast"
      role="status"
      aria-live="polite"
      hidden={message === null}
      data-material="toast"
      onMouseEnter={() => onHold?.(true)}
      onMouseLeave={() => onHold?.(false)}
      onFocus={() => onHold?.(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) onHold?.(false)
      }}
    >
      <span className="toast-text">{message}</span>
      {action && message !== null && (
        <button type="button" className="toast-action" onClick={action.onClick}>
          {action.label}
        </button>
      )}
    </div>
  )
}
