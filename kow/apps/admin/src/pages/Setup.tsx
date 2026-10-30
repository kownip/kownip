import { useState, type FormEvent } from 'react'
import { Navigate, useNavigate } from 'react-router'
import { useAuth, useNeedsSetup } from '../api/auth'
import { ApiError } from '../api/client'
import { PASSWORD_MAX_BYTES, PASSWORD_MIN, USERNAME_RULE } from '../api/users'
import { AuthCard, AuthField, AuthPending } from '../components/AuthCard'
import './pages.css'

/** The rules the server states, checked first so a typo costs no request. One line, or null when it is fine. */
export function setupProblem(f: { username: string; password: string; confirm: string }): string | null {
  if (!USERNAME_RULE.test(f.username)) return 'Username: 3 to 32 characters, lowercase letters, digits, dot, dash or underscore.'
  if (f.password.length < PASSWORD_MIN) return `Password: at least ${PASSWORD_MIN} characters.`
  if (new TextEncoder().encode(f.password).length > PASSWORD_MAX_BYTES) return 'Password is too long.'
  if (f.password !== f.confirm) return 'The two passwords do not match.'
  return null
}

export function setupError(err: unknown): string {
  if (err instanceof ApiError) {
    if (err.code === 'invalid_setup_code') return "That setup code is wrong. It is printed in the server's startup log."
    if (err.code === 'invalid_username') return 'That username is not allowed.'
    if (err.code === 'invalid_password') return 'That password is not allowed.'
  }
  return 'Could not create the account. Check that the server is reachable and try again.'
}

/** First run: a server with no accounts shows this instead of the login page. */
export function Setup() {
  const { state, createAdmin } = useAuth()
  const { loading, needsSetup } = useNeedsSetup()
  const navigate = useNavigate()
  const [form, setForm] = useState({ setup_code: '', username: '', display_name: '', password: '', confirm: '' })
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const set = (key: keyof typeof form) => (e: { target: { value: string } }) => setForm({ ...form, [key]: e.target.value })

  if (state.status === 'signedIn') return <Navigate to="/dashboard" replace />
  if (loading) return <AuthPending />
  // Someone else finished setup first, or it was never needed: the login page is the way in.
  if (!needsSetup) return <Navigate to="/login" replace />

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (busy) return
    const username = form.username.trim()
    const problem = setupProblem({ username, password: form.password, confirm: form.confirm })
    if (problem) {
      setError(problem)
      return
    }
    setBusy(true)
    setError(null)
    try {
      await createAdmin({ setup_code: form.setup_code.trim(), username, display_name: form.display_name.trim() || username, password: form.password })
    } catch (err) {
      if (err instanceof ApiError && err.code === 'already_set_up') {
        navigate('/login', { replace: true })
        return
      }
      setError(setupError(err))
      setBusy(false)
    }
  }

  return (
    <AuthCard title="Set up KOW" lead="This server has no accounts yet. Create the first administrator.">
      <form className="auth-form" onSubmit={submit}>
        <AuthField
          label="Setup code"
          hint="Printed in the server's startup log."
          name="setup_code"
          type="password"
          autoComplete="off"
          spellCheck={false}
          required
          value={form.setup_code}
          onChange={set('setup_code')}
        />
        <AuthField label="Username" name="username" autoComplete="username" autoCapitalize="none" spellCheck={false} required value={form.username} onChange={set('username')} />
        <AuthField label="Display name" name="display_name" autoComplete="name" value={form.display_name} onChange={set('display_name')} />
        <AuthField label="Password" name="password" type="password" autoComplete="new-password" required value={form.password} onChange={set('password')} hint={`At least ${PASSWORD_MIN} characters.`} />
        <AuthField label="Confirm password" name="confirm" type="password" autoComplete="new-password" required value={form.confirm} onChange={set('confirm')} />
        {error && <p className="auth-error" role="alert">{error}</p>}
        <button type="submit" className="btn primary" disabled={busy}>
          {busy ? 'Creating…' : 'Create administrator'}
        </button>
      </form>
    </AuthCard>
  )
}
