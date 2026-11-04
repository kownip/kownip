import { useId, useState, type FormEvent } from 'react'
import { changePassword, Drawer, PASSWORD_HINT, passwordProblem, passwordRefusal, type PasswordField, type PasswordRefusal } from '@kow/shared'
import './ListPage.css'

type FieldName = PasswordField
type Refusal = PasswordRefusal
export { passwordRefusal, passwordProblem }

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
