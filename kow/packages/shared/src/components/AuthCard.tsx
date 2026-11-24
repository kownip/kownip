import { useId, type ComponentProps, type ReactNode } from 'react'
import { KownipMark } from '../icons'
import { TextInput } from './Fields'
import { SigninArt } from './SigninArt'
import './AuthCard.css'

/** The screen for anything before the app: a column with the kownip tile, a big title and the form, and the
    sign-in picture beside it. It has no header or side rail, because there is no signed-in person to navigate for.
    `footer` sits at the bottom of the column: a quiet link or hint, such as "Other ways to sign in". */
export function AuthCard({ title, lead, footer, children }: { title: ReactNode; lead?: string; footer?: ReactNode; children?: ReactNode }) {
  return (
    <main className="auth">
      <div className="auth-side">
        <section className="auth-main" aria-labelledby="auth-title">
          <div className="auth-tile"><KownipMark /></div>
          <h1 id="auth-title">{title}</h1>
          {lead && <p className="auth-lead">{lead}</p>}
          {children}
        </section>
        {footer && <div className="auth-foot">{footer}</div>}
      </div>
      <SigninArt />
    </main>
  )
}

/** A labelled field for the pre-app forms. `hint` is one quiet line under the input. */
export function AuthField({ label, hint, ...input }: { label: string; hint?: string } & ComponentProps<'input'>) {
  const id = useId()
  return (
    <div className="auth-field">
      <label htmlFor={id}>{label}</label>
      <TextInput id={id} aria-describedby={hint ? `${id}-hint` : undefined} {...input} />
      {hint && <span id={`${id}-hint`} className="auth-hint">{hint}</span>}
    </div>
  )
}

/** What shows while the first question (who is signed in, is setup needed) is still out. */
export function AuthPending() {
  return <div aria-busy="true" />
}
