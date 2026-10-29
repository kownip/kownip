import type { ReactNode } from 'react'
import { KowMark } from '../icons'
import { Backdrop } from './Backdrop'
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
