import { useEffect, useRef, useState, type FormEvent } from 'react'
import { Navigate, useSearchParams } from 'react-router'
import { useAuth, useNeedsSetup } from '../api/auth'
import { describeError } from '../api/errors'
import { ApiError } from '../api/request'
import { AuthCard, AuthField, AuthPending } from './AuthCard'

/** `next` is a path inside KOW. Anything else (another site, the login page itself) goes `home`. */
export function safeNext(raw: string | null, home = '/'): string {
  if (!raw || !raw.startsWith('/') || raw.startsWith('//') || raw.startsWith('/login')) return home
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
  return `Could not sign in. ${describeError(err, '').message}`
}

export interface LoginProps {
  /** Where a sign-in with no valid `next` lands. */
  home?: string
  /** The first-run setup page. A server with no accounts is sent there; omit it where none exists. */
  setupPath?: string
}

export function Login({ home = '/', setupPath }: LoginProps) {
  const { state, signIn } = useAuth()
  const { loading, needsSetup } = useNeedsSetup()
  const next = safeNext(useSearchParams()[0].get('next'), home)
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const usernameField = useRef<HTMLInputElement>(null)
  useEffect(() => usernameField.current?.focus(), [loading])

  if (state.status === 'signedIn') return <Navigate to={next} replace />
  if (loading) return <AuthPending />
  // A server with no accounts has nobody to sign in: first run starts at the setup page.
  if (needsSetup && setupPath) return <Navigate to={setupPath} replace />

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
        <AuthField
          label="Username"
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
        <AuthField
          label="Password"
          name="password"
          type="password"
          autoComplete="current-password"
          required
          value={password}
          aria-invalid={error ? true : undefined}
          onChange={(e) => setPassword(e.target.value)}
        />
        {error && <p className="auth-error" role="alert">{error}</p>}
        <button type="submit" className="btn primary" disabled={busy}>
          {busy ? 'Signing in…' : 'Sign in'}
        </button>
      </form>
    </AuthCard>
  )
}
