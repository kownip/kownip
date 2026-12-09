import { useId, useState, type FormEvent } from 'react'
import {
  ApiError, Drawer, TextInput, passkeysSupported, passwordsOn, reauthenticateError, reauthenticateWithPasskey, reauthenticateWithPassword,
  usePhoneLayout, useServerInfo,
} from '@kow/shared'

// The password form leaves when moss accepts: focus moves to the button that takes its place.
const focusOnMount = (el: HTMLButtonElement | null) => el?.focus()

/** Asks the signed-in person to confirm who they are before a change that needs a recent sign-in (adding a passkey).
    A centred dialog, a bottom sheet on a phone. After moss accepts, the dialog stays open with an "Add passkey" button:
    `onAdd` runs from that tap, because Safari opens the passkey prompt only right after a tap. `onCancel` changes nothing.
    The password field shows when the account has a password and the server takes passwords; the passkey button shows
    when the account has a passkey and the browser can use it. */
export function ConfirmItsYou({ hasPassword, hasPasskey, onAdd, onCancel }: {
  hasPassword: boolean
  hasPasskey: boolean
  onAdd: () => void
  onCancel: () => void
}) {
  const phone = usePhoneLayout()
  const info = useServerInfo()
  const formId = useId()
  const [password, setPassword] = useState('')
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [confirmed, setConfirmed] = useState(false)
  // moss said password sign-in is off while this was open.
  const [passwordOff, setPasswordOff] = useState(false)
  const withPassword = hasPassword && passwordsOn(info.data) !== false && !passwordOff
  const withPasskey = hasPasskey && passkeysSupported()

  const fail = (err: unknown, method: 'password' | 'passkey') => {
    if (err instanceof ApiError && err.code === 'password_signin_off') setPasswordOff(true)
    setError(reauthenticateError(err, method))
  }

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (pending || !password) return
    setPending(true)
    setError(null)
    try {
      await reauthenticateWithPassword(password)
      setConfirmed(true)
    } catch (err) {
      fail(err, 'password')
      setPassword('')
    }
    setPending(false)
  }

  const confirmWithPasskey = async () => {
    if (pending) return
    setPending(true)
    setError(null)
    try {
      if (await reauthenticateWithPasskey()) setConfirmed(true)
    } catch (err) {
      fail(err, 'passkey')
    }
    setPending(false)
  }

  const footer = confirmed ? (
    <>
      <button className="btn" type="button" onClick={onCancel}>Cancel</button>
      <button className="btn primary" type="button" onClick={onAdd} ref={focusOnMount}>Add passkey</button>
    </>
  ) : (
    <>
      <button className="btn" type="button" onClick={onCancel} disabled={pending}>Cancel</button>
      {withPassword && (
        <button className="btn primary" type="submit" form={formId} disabled={pending || !password}>{pending ? 'Confirming…' : 'Confirm'}</button>
      )}
    </>
  )

  return (
    <Drawer title="Confirm it's you" description="You signed in a while ago. Confirm it's you to add a passkey." onClose={() => { if (!pending) onCancel() }}
      variant={phone ? 'bottom' : 'modal'} className="pf-confirm" footer={footer}>
      {confirmed ? (
        <p className="pf-hint" role="status">Confirmed. Add the passkey now.</p>
      ) : (
        <div className="pf-form">
          {phone && <p className="pf-hint">You signed in a while ago. Confirm it's you to add a passkey.</p>}
          {withPassword && (
            <form id={formId} className="pf-field" onSubmit={(e) => void submit(e)} aria-label="Confirm with your password">
              <label htmlFor={`${formId}-password`}>Password</label>
              <TextInput id={`${formId}-password`} type="password" autoComplete="current-password" value={password} data-autofocus=""
                onChange={(e) => { setPassword(e.target.value); setError(null) }} />
            </form>
          )}
          {withPasskey && (
            <button type="button" className="btn" onClick={() => void confirmWithPasskey()} disabled={pending}>Use a passkey</button>
          )}
          {!withPassword && !withPasskey && (
            <p className="pf-hint">Sign out, sign in again, then add the passkey.</p>
          )}
          {error && <p className="pf-error" role="alert">{error}</p>}
        </div>
      )}
    </Drawer>
  )
}
