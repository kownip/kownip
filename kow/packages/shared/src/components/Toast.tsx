import type { ReactNode } from 'react'
import './Toast.css'

export function Toast({ message }: { message: ReactNode }) {
  return (
    <div className="toast" role="status" aria-live="polite" hidden={message === null} data-material="toast">
      {message}
    </div>
  )
}
