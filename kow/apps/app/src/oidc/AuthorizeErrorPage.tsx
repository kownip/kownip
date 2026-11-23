import { useSearchParams } from 'react-router'
import { AuthCard } from '@kow/shared'
import './oidc.css'

/** Where moss sends the browser when an app's request cannot be trusted. It shows the reason as text and has no link
    back to the app. */
export function AuthorizeErrorPage() {
  const [params] = useSearchParams()
  const code = params.get('error')
  return (
    <AuthCard title="This sign-in request can't be used" lead={params.get('error_description') ?? undefined}>
      {code && <p className="oidc-code">{code}</p>}
    </AuthCard>
  )
}
