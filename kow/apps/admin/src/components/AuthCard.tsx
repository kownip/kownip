import { useId, type ComponentProps, type ReactNode } from 'react'
import { KowMark } from '../icons'
import { Backdrop } from './Backdrop'
import { TextInput } from './Fields'
import { Surface } from './Surface'
import './AuthCard.css'

/** The screen for anything before the app: the backdrop, the KOW mark and one quiet card. It has no
    header or rail, because there is no signed-in person to navigate for. */
export function AuthCard({ title, lead, children }: { title: string; lead?: string; children?: ReactNode }) {
  return (
    <>
      <Backdrop />
      <main className="auth">
        <div className="auth-brand">
          <KowMark />
          <span className="wm">KOW</span>
        </div>
        <Surface as="section" className="auth-card" aria-labelledby="auth-title">
          <h1 id="auth-title">{title}</h1>
          {lead && <p className="auth-lead">{lead}</p>}
          {children}
        </Surface>
      </main>
    </>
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
  return <><Backdrop /><div aria-busy="true" /></>
}
