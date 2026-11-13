import type { ReactNode } from 'react'
import { useNavigate } from 'react-router'
import { AccountMenu, Backdrop, SettingsIcon, Shell, type ShellItem } from '@kow/shared'

/** The preferences shell: Back to app, then Administration (an admin only, first so the way into the system
    configuration is the most visible), then the preference sections. `openAdmin` slides over to the portal. */
export function PreferencesShell({ sections, admin, openAdmin, children }: { sections: ShellItem[]; admin: boolean; openAdmin: () => void; children: ReactNode }) {
  const navigate = useNavigate()
  return (
    <>
      <Backdrop />
      <Shell
        groups={[
          ...(admin ? [[{ to: '/admin/dashboard', label: 'Administration', short: 'Admin', icon: <SettingsIcon />, onSelect: openAdmin }]] : []),
          sections,
        ]}
        exit={{ href: '#/', label: 'Back to app' }}
        brandHref="#/"
        brandLabel="Back to app"
        account={<AccountMenu onPreferences={() => navigate('/preferences')} onSettings={admin ? openAdmin : undefined} />}
      >
        {children}
      </Shell>
    </>
  )
}
