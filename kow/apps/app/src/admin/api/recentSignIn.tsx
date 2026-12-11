/* Admin changes that need a recent sign-in. moss answers 403 `recent_sign_in_required` when the session signed in
   over 10 minutes ago, and writes nothing, so the same request can be sent again. A guarded mutation asks
   "Confirm it's you", and after the person confirms it sends the request once more. */
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { useMutation, type MutateOptions, type UseMutationOptions, type UseMutationResult } from '@tanstack/react-query'
import { ConfirmItsYou, needsRecentSignIn, useConfirmMethods } from '@kow/shared'

/** The person closed "Confirm it's you". Nothing was written. */
export class NotConfirmed extends Error {
  constructor() {
    super('The change was not confirmed.')
    this.name = 'NotConfirmed'
  }
}

/** Runs `call`. When moss wants a recent sign-in, waits for `confirm`. If the person confirms, runs `call` once more and
    gives its answer or its error (a second `recent_sign_in_required` too). If not, throws `NotConfirmed`. */
export async function withRecentSignIn<T>(call: () => Promise<T>, confirm: () => Promise<boolean>): Promise<T> {
  try {
    return await call()
  } catch (err) {
    if (!needsRecentSignIn(err)) throw err
    if (!(await confirm())) throw new NotConfirmed()
    return call()
  }
}

const Confirm = createContext<(() => Promise<boolean>) | null>(null)

/** Shows "Confirm it's you" when a guarded call asks for it. Calls that ask while the dialog is open share its
    answer. */
export function RecentSignInProvider({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false)
  const waiting = useRef<{ answer: Promise<boolean>; resolve: (ok: boolean) => void } | null>(null)

  const confirm = useCallback(() => {
    if (!waiting.current) {
      let resolve: (ok: boolean) => void = () => {}
      const answer = new Promise<boolean>((r) => { resolve = r })
      waiting.current = { answer, resolve }
      setOpen(true)
    }
    return waiting.current.answer
  }, [])

  const settle = (ok: boolean) => {
    const current = waiting.current
    waiting.current = null
    setOpen(false)
    current?.resolve(ok)
  }

  // The portal closed with the dialog open: the change is not confirmed.
  useEffect(() => () => waiting.current?.resolve(false), [])

  return (
    <Confirm.Provider value={confirm}>
      {children}
      {open && <ConfirmDialog onConfirmed={() => settle(true)} onCancel={() => settle(false)} />}
    </Confirm.Provider>
  )
}

function ConfirmDialog({ onConfirmed, onCancel }: { onConfirmed: () => void; onCancel: () => void }) {
  const methods = useConfirmMethods(true)
  if (!methods) return null
  return <ConfirmItsYou {...methods} action="make this change" onConfirmed={onConfirmed} onCancel={onCancel} />
}

/** Asks "Confirm it's you". Resolves true when the person confirmed. */
export function useConfirmItsYou(): () => Promise<boolean> {
  const confirm = useContext(Confirm)
  if (!confirm) throw new Error('useConfirmItsYou needs a RecentSignInProvider above it.')
  return confirm
}

/** `useMutation` for a change that can need a recent sign-in. On `recent_sign_in_required` it asks "Confirm it's you"
    and stays pending meanwhile; after the person confirms, it sends the same request once more. If the person
    cancels, the mutation goes back to idle and no `onSuccess`, `onError` or `onSettled` runs (the hook's or the
    call's), so the form keeps its values and shows no error. `mutateAsync` rejects with `NotConfirmed` then. */
export function useGuardedMutation<TData, TVariables = void, TContext = unknown>(
  options: Omit<UseMutationOptions<TData, Error, TVariables, TContext>, 'mutationFn'> & { mutationFn: (variables: TVariables) => Promise<TData> },
): UseMutationResult<TData, Error, TVariables, TContext> {
  const confirm = useConfirmItsYou()
  const { mutationFn, onError, onSettled } = options
  const mutation = useMutation<TData, Error, TVariables, TContext>({
    ...options,
    mutationFn: (variables) => withRecentSignIn(() => mutationFn(variables), confirm),
    onError: onError && ((error, ...rest) => (error instanceof NotConfirmed ? undefined : onError(error, ...rest))),
    onSettled: onSettled && ((data, error, ...rest) => (error instanceof NotConfirmed ? undefined : onSettled(data, error, ...rest))),
  })
  const { mutate: send, reset } = mutation
  const mutate = useCallback((...[variables, callbacks]: Parameters<typeof send>) => {
    const guarded: MutateOptions<TData, Error, TVariables, TContext> = {
      ...callbacks,
      onError: (error, ...rest) => {
        if (error instanceof NotConfirmed) reset()
        else callbacks?.onError?.(error, ...rest)
      },
      onSettled: (data, error, ...rest) => {
        if (!(error instanceof NotConfirmed)) callbacks?.onSettled?.(data, error, ...rest)
      },
    }
    // The tuple type makes `variables` optional when it is void; the values are the caller's own.
    send(...([variables, guarded] as Parameters<typeof send>))
  }, [send, reset])
  return { ...mutation, mutate }
}
