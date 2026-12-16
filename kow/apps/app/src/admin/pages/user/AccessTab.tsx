import { AccessLibrariesCard } from './AccessLibrariesCard'
import { AccessLimitsCard } from './AccessLimitsCard'
import { AccessPermissionsCard } from './AccessPermissionsCard'
import { AccessProfileCard } from './AccessProfileCard'
import type { UserTabProps } from './userTabs'
import '../Users.css'
import './AccessTab.css'

/** Four cards. Each profile, permission and library card is its own form with its own draft. */
export function AccessTab({ user }: UserTabProps) {
  return (
    <div className="user-cards">
      <div className="user-cards-col">
        <AccessProfileCard user={user} />
        <AccessPermissionsCard user={user} />
      </div>
      <div className="user-cards-col">
        <AccessLibrariesCard user={user} />
        <AccessLimitsCard />
      </div>
    </div>
  )
}
