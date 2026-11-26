import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { describeError, type ErrorDescription } from '../api/errors'
import { ErrorDialog } from '../components/ErrorDialog'
import { Toast, type ToastAction } from '../components/Toast'

const HIDE_AFTER_MS = 3800
/** A toast with a button stays longer, so there is time to reach it. */
const HIDE_WITH_ACTION_MS = 8000

export interface ToastOptions {
  /** One button after the message. */
  action?: ToastAction
  /** Stays until the next toast replaces it, for work that is still running (a search job). */
  sticky?: boolean
}

type ShowToast = (message: ReactNode, options?: ToastOptions) => void

interface ToastApi {
  show: ShowToast
  /** Opens the error details dialog. */
  details: (error: ErrorDescription) => void
}

const ToastContext = createContext<ToastApi | null>(null)

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toast, setToast] = useState<{ message: ReactNode; action?: ToastAction }>({ message: null })
  const [error, setError] = useState<ErrorDescription | null>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const wait = useRef(HIDE_AFTER_MS)
  const held = useRef(false)
  const sticky = useRef(false)

  const arm = useCallback(() => {
    clearTimeout(timer.current)
    if (held.current || sticky.current) return
    timer.current = setTimeout(() => setToast({ message: null }), wait.current)
  }, [])

  const show = useCallback<ShowToast>((message, options) => {
    wait.current = options?.action ? HIDE_WITH_ACTION_MS : HIDE_AFTER_MS
    held.current = false
    sticky.current = !!options?.sticky
    setToast({ message, action: options?.action })
    arm()
  }, [arm])

  const onHold = useCallback((on: boolean) => {
    held.current = on
    if (on) clearTimeout(timer.current)
    else arm()
  }, [arm])

  useEffect(() => () => clearTimeout(timer.current), [])

  const value = useMemo<ToastApi>(() => ({ show, details: setError }), [show])
  const action = toast.action && {
    ...toast.action,
    onClick: () => {
      setToast({ message: null })
      toast.action?.onClick()
    },
  }
  return (
    <ToastContext.Provider value={value}>
      {children}
      <Toast message={toast.message} action={action} onHold={onHold} />
      {error && <ErrorDialog error={error} onClose={() => setError(null)} onDone={(text) => show(text)} />}
    </ToastContext.Provider>
  )
}

export function useToast(): ShowToast {
  const ctx = useContext(ToastContext)
  if (!ctx) throw new Error('useToast needs a ToastProvider')
  return ctx.show
}

/** Opens the error details dialog: code, request id, the report and Send to admin. Does nothing outside a
    `ToastProvider`. */
export function useErrorDetails(): (error: ErrorDescription) => void {
  const ctx = useContext(ToastContext)
  return ctx?.details ?? noop
}

/** Shows an error as a toast with a "Details" button. `fallback` is the title, such as "Couldn't save the
    profile". */
export function useErrorToast(): (err: unknown, fallback: string) => void {
  const ctx = useContext(ToastContext)
  if (!ctx) throw new Error('useErrorToast needs a ToastProvider')
  const { show, details } = ctx
  return useCallback(
    (err: unknown, fallback: string) => {
      const error = describeError(err, fallback)
      show(`${error.title}. ${error.message}`, { action: { label: 'Details', onClick: () => details(error) } })
    },
    [show, details],
  )
}

const noop = () => {}

/** The text a mock action shows. Nothing is sent to moss. */
export const mockMessage = (action: string) => `${action}: mock action in this prototype, nothing was sent to kownip.`
