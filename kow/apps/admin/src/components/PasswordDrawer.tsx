import { useId, useState, type FormEvent } from 'react'
import { changePassword } from '../api/auth'
import { ApiError } from '../api/client'
import { PASSWORD_HINT, PASSWORD_MAX_BYTES, PASSWORD_MIN } from '../api/users'
import { Drawer } from './Drawer'

type FieldName = 'current' | 'next' | 'confirm'
interface Refusal { field?: FieldName; text: string }

/** What the person sees for a refusal. The server answers a wrong current password and a missing session with
    different codes, and counts wrong guesses against the same limit as signing in. */
export function passwordRefusal(error: unknown): Refusal {
  if (error instanceof ApiError) {
    if (error.code === 'invalid_credentials') return { field: 'current', text: 'That is not your current password.' }
    if (error.code === 'too_many_attempts') {
      return { text: error.retryAfter ? `Too many attempts. Try again in ${error.retryAfter} seconds.` : 'Too many attempts. Try again in a while.' }
    }
    if (error.status === 400) return { field: 'next', text: PASSWORD_HINT }
  }
  return { text: "Couldn't change the password. Check that the server is reachable and try again." }
}

/** Checked before sending, so a typo costs no request (and no guess against the limit). */
export function passwordProblem(f: { current: string; next: string; confirm: string }): Refusal | null {
  if (!f.current) return { field: 'current', text: 'Enter your current password.' }
  if (f.next.length < PASSWORD_MIN || new TextEncoder().encode(f.next).length > PASSWORD_MAX_BYTES) return { field: 'next', text: PASSWORD_HINT }
  if (f.next === f.current) return { field: 'next', text: 'Choose a password you are not using now.' }
  if (f.confirm !== f.next) return { field: 'confirm', text: 'The two new passwords do not match.' }
  return null
}

/** Change your own password. Works for any signed-in person; the account menu opens it. */
export function PasswordDrawer({ onClose, onChanged }: { onClose: () => void; onChanged: (message: string) => void }) {
  const ids = { current: useId(), next: useId(), confirm: useId() }
  const [form, setForm] = useState({ current: '', next: '', confirm: '' })
  const [refusal, setRefusal] = useState<Refusal>()
  const [pending, setPending] = useState(false)
  const set = (key: FieldName) => (e: { target: { value: string } }) => {
    setForm({ ...form, [key]: e.target.value })
    setRefusal(undefined)
  }

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (pending) return
    const problem = passwordProblem(form)
    if (problem) return setRefusal(problem)
    setPending(true)
    try {
      await changePassword(form.current, form.next)
      onChanged('Password changed. Your other sessions were signed out.')
    } catch (error) {
      setRefusal(passwordRefusal(error))
      setPending(false)
    }
  }

  const field = (name: FieldName, label: string, hint?: string, autoComplete = 'new-password') => (
    <div className="field">
      <label htmlFor={ids[name]}>{label}</label>
      <input
        id={ids[name]}
        type="password"
        value={form[name]}
        onChange={set(name)}
        autoComplete={autoComplete}
        aria-invalid={refusal?.field === name ? true : undefined}
        aria-describedby={[hint ? `${ids[name]}-hint` : '', refusal?.field === name ? `${ids[name]}-error` : ''].filter(Boolean).join(' ') || undefined}
        data-autofocus={name === 'current' ? '' : undefined}
      />
      {hint && <span className="field-hint" id={`${ids[name]}-hint`}>{hint}</span>}
      {refusal?.field === name && <p className="form-error" id={`${ids[name]}-error`} role="alert">{refusal.text}</p>}
    </div>
  )

  return (
    <Drawer title="Change password" onClose={onClose}>
      <form className="edit-form" onSubmit={submit} aria-label="Change password">
        {field('current', 'Current password', undefined, 'current-password')}
        {field('next', 'New password', `${PASSWORD_HINT} Signs you out of your other sessions.`)}
        {field('confirm', 'Confirm new password')}
        {refusal && !refusal.field && <p className="form-error" role="alert">{refusal.text}</p>}
        <div className="edit-actions">
          <button className="btn" type="button" onClick={onClose}>Cancel</button>
          <button className="btn primary" type="submit" disabled={pending}>{pending ? 'Saving…' : 'Change password'}</button>
        </div>
      </form>
    </Drawer>
  )
}
