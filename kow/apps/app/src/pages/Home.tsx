import { Backdrop, KowMark, Panel, useAuth } from '@kow/shared'
import './Home.css'

/** The landing screen: who is signed in, the way to the admin app for an admin, and an empty state
    until the browse screens exist. */
export function Home() {
  const { state, signOut } = useAuth()
  if (state.status !== 'signedIn') return null
  const { user } = state
  const name = user.display_name || user.username
  return (
    <>
      <Backdrop />
      <main className="home">
        <header className="home-head">
          <span className="home-brand"><KowMark /><span className="wm">KOW</span></span>
          <span className="home-user">{name}</span>
          {user.is_admin && <a className="btn" href="../admin/">Admin</a>}
          <button type="button" className="btn" onClick={() => void signOut()}>Sign out</button>
        </header>
        <Panel title={`Welcome, ${name}`}>
          <p className="home-empty">Nothing to watch yet. Your libraries will appear here.</p>
        </Panel>
      </main>
    </>
  )
}
