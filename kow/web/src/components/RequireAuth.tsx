import type { ReactNode } from 'react'
import { Navigate, useLocation } from 'react-router'
import { useAuth } from '../api/auth'
import { AuthCard } from './AuthCard'
import { Backdrop } from './Backdrop'
import '../pages/pages.css'

/** The gate: the app renders only for a signed-in admin. KOW manages the server, so a viewer account gets a
    short explanation and a way out rather than a portal where every action would be refused. */
export function RequireAuth({ children }: { children: ReactNode }) {
  const { state, signOut } = useAuth()
  const { pathname, search } = useLocation()

  if (state.status === 'loading') return <><Backdrop /><div aria-busy="true" /></>
  if (state.status === 'signedOut') {
    const next = pathname === '/' ? '' : `?next=${encodeURIComponent(pathname + search)}`
    return <Navigate to={`/login${next}`} replace />
  }
  if (!state.user.is_admin) {
    return (
      <AuthCard
        title="Admins only"
        lead={`${state.user.display_name || state.user.username} can't manage this server. KOW is for the person running the server; use a playback app to watch.`}
      >
        <div className="auth-form">
          <button type="button" className="btn" onClick={() => void signOut()}>Sign out</button>
        </div>
      </AuthCard>
    )
  }
  return <>{children}</>
}
