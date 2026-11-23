import { Link } from 'react-router'
import { AuthCard } from '@kow/shared'

export function SignedOutPage() {
  return (
    <AuthCard title="You are signed out of kownip.">
      <div className="auth-form"><Link className="btn primary" to="/login">Sign in</Link></div>
    </AuthCard>
  )
}
