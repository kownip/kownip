import { EmptyState, UsersIcon } from '@kow/shared'
import { Link } from '../../router'
import { Card } from '../insights/InsightsParts'
import type { UserTabProps } from './userTabs'

/** kownip has no profiles inside an account, so the tab says how to do it. */
export function ProfilesTab({ user }: UserTabProps) {
  return (
    <Card title="Profiles">
      <EmptyState
        fill={false}
        icon={<UsersIcon />}
        action={<Link className="btn" to="/users">Go to Users</Link>}
      >
        {`kownip has no profiles inside an account. This account is one person, ${user.display_name}. To give another person their own history and preferences, add a user.`}
      </EmptyState>
    </Card>
  )
}
