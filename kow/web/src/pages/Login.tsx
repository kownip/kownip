import { useEffect, useId, useRef, useState, type FormEvent } from 'react'
import { Navigate, useSearchParams } from 'react-router'
import { useAuth } from '../api/auth'
import { ApiError } from '../api/client'
import { AuthCard } from '../components/AuthCard'
import { TextInput } from '../components/Fields'
import './pages.css'

const HOME = '/dashboard'

/** `next` is a path inside KOW. Anything else (another site, the login page itself) goes home. */
export function safeNext(raw: string | null): string {
  if (!raw || !raw.startsWith('/') || raw.startsWith('//') || raw.startsWith('/login')) return HOME
  return raw
}

/** One line for whatever went wrong. moss answers every bad sign-in alike, so this never says which part was wrong. */
export function loginError(err: unknown): string {
  if (err instanceof ApiError) {
    if (err.code === 'invalid_credentials') return 'Wrong username or password.'
    if (err.code === 'too_many_attempts') {
      return err.retryAfter ? `Too many attempts. Try again in ${err.retryAfter} seconds.` : 'Too many attempts. Try again in a while.'
    }
  }
  return 'Could not sign in. Check that the server is reachable and try again.'
}

export function Login() {
  const { state, signIn } = useAuth()
  const next = safeNext(useSearchParams()[0].get('next'))
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const id = useId()
  const usernameField = useRef<HTMLInputElement>(null)
  useEffect(() => usernameField.current?.focus(), [])

  if (state.status === 'signedIn') return <Navigate to={next} replace />

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await signIn(username.trim(), password)
    } catch (err) {
      setError(loginError(err))
      setPassword('')
      setBusy(false)
    }
  }

  return (
    <AuthCard title="Sign in" lead="Use your account to continue.">
      <form className="auth-form" onSubmit={submit}>
        <div className="auth-field">
          <label htmlFor={`${id}-username`}>Username</label>
          <TextInput
            id={`${id}-username`}
            ref={usernameField}
            name="username"
            autoComplete="username"
            autoCapitalize="none"
            spellCheck={false}
            required
            value={username}
            aria-invalid={error ? true : undefined}
            onChange={(e) => setUsername(e.target.value)}
          />
        </div>
        <div className="auth-field">
          <label htmlFor={`${id}-password`}>Password</label>
          <TextInput
            id={`${id}-password`}
            name="password"
            type="password"
            autoComplete="current-password"
            required
            value={password}
            aria-invalid={error ? true : undefined}
            onChange={(e) => setPassword(e.target.value)}
          />
        </div>
        {error && <p className="auth-error" role="alert">{error}</p>}
        <button type="submit" className="btn primary" disabled={busy}>
          {busy ? 'Signing in…' : 'Sign in'}
        </button>
      </form>
    </AuthCard>
  )
}
