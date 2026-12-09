import { useRef, useState } from 'react'
import { ApiError, Segmented, copyText, describeError } from '@kow/shared'
import { createLoginCode, loginLink, type LoginCode, type User } from '../api/queries/users'

const EXPIRY: Record<string, number> = { '1 hour': 60, '24 hours': 24 * 60, '7 days': 7 * 24 * 60 }

/** Makes a one-time sign-in link for one person. The link lives in this component's state only: closing the
    drawer, or "Done", forgets it, and moss cannot show it again. */
export function SignInLink({ user }: { user: User }) {
  const [expiry, setExpiry] = useState('1 hour')
  const [made, setMade] = useState<{ code: LoginCode; link: string } | null>(null)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)
  const field = useRef<HTMLInputElement>(null)

  const create = async () => {
    setPending(true)
    setError(null)
    setCopied(false)
    try {
      const code = await createLoginCode(user.id, EXPIRY[expiry] ?? 60)
      setMade({ code, link: loginLink(code.code) })
    } catch (err) {
      setError(err instanceof ApiError && err.code === 'invalid_ttl' ? 'Pick a time from 1 minute to 7 days.' : describeError(err, '').message)
    }
    setPending(false)
  }

  const copy = async () => {
    field.current?.select()
    setCopied(await copyText(made?.link ?? ''))
  }

  return (
    <section className="drawer-section" aria-label="Sign-in link">
      <h3>Sign-in link</h3>
      {made ? (
        <div className="signin-link">
          <p className="drawer-note">
            Anyone with this link can sign in as {user.display_name} once, until {new Date(made.code.expires_at).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })}. Creating a new link cancels older ones.
          </p>
          <div className="link-row">
            <input ref={field} readOnly aria-label="One-time link" value={made.link} onFocus={(e) => e.currentTarget.select()} />
            <button className="btn" type="button" onClick={() => void copy()}>{copied ? 'Copied' : 'Copy'}</button>
          </div>
          <button className="btn" type="button" onClick={() => setMade(null)}>Done</button>
        </div>
      ) : (
        <>
          <p className="drawer-note">Let {user.display_name} sign in once without a password, for example to add a passkey.</p>
          <Segmented label="Link expires after" options={Object.keys(EXPIRY)} value={expiry} onChange={setExpiry} />
          {error && <p className="form-error" role="alert">{error}</p>}
          <button className="btn" type="button" disabled={pending} onClick={() => void create()}>{pending ? 'Creating…' : 'Create sign-in link'}</button>
        </>
      )}
    </section>
  )
}
