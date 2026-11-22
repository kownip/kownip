import { useAuth } from '../api/auth'
import { describeError } from '../api/errors'
import { useErrorDetails } from '../hooks/useToast'
import './ErrorPanel.css'

export interface ErrorPanelProps {
  /** The thrown value, such as react-query's `query.error`. */
  error: unknown
  /** The heading, such as "Couldn't load the queue". */
  title: string
  /** Loads again; leave out when there is nothing to retry. */
  onRetry?: () => void
  /** The label of the retry button. Default "Retry". */
  retryLabel?: string
  /** Text to show instead of the error's own message. Details still shows the error's message. */
  message?: string
}

/** What a page shows when it cannot load: the message, Retry and Details. An admin also sees the code and the
    request id; for others they are behind Details. */
export function ErrorPanel({ error, title, onRetry, retryLabel = 'Retry', message }: ErrorPanelProps) {
  const described = describeError(error, title)
  const details = useErrorDetails()
  const { state } = useAuth()
  const admin = state.status === 'signedIn' && state.user.is_admin
  return (
    <div className="error-panel" role="alert">
      <p className="error-panel-title">{described.title}</p>
      <p className="error-panel-message">{message ?? described.message}</p>
      {admin && (described.code || described.requestId) && (
        <p className="error-panel-facts">
          {described.code && <code>{described.code}</code>}
          {described.requestId && <code>{described.requestId}</code>}
        </p>
      )}
      <div className="error-panel-actions">
        {onRetry && (
          <button type="button" className="btn" onClick={onRetry}>
            {retryLabel}
          </button>
        )}
        <button type="button" className="btn" onClick={() => details(described)}>
          Details
        </button>
      </div>
    </div>
  )
}
