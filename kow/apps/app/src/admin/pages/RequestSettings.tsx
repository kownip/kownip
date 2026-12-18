/* The Requests settings view (`/requests/settings/<tab>`), laid out as the Library settings: General (approval and the
   defaults a request uses), then the rules that pick a release (Profiles, Formats, Sizes). Each tab is a route, so
   the side rail lists the tabs under Requests. */
import { useParams } from 'react-router'
import { PageHeader, SettingsArea, SettingsTabs } from '@kow/shared'
import { REQUEST_SETTINGS_TABS, REQUESTS_PATH, REQUESTS_SETTINGS } from '../components/navItems'
import { pageLead } from '../components/PageLead'
import { SectionGear } from '../components/SectionNav'
import { SettingsToggle } from '../components/SettingsToggle'
import { Navigate, useNavigate } from '../router'
import { RequestSettingsPanel } from './acquisition/RequestSettingsPanel'
import { ReleaseRules } from './ReleaseSettings'
import './pages.css'
import './Settings.css'
import './Acquisition.css'

const TABS = REQUEST_SETTINGS_TABS.map(({ id, label }) => ({ id, label }))

function TabBody({ id }: { id: string }) {
  if (id === 'profiles' || id === 'formats' || id === 'sizes') return <ReleaseRules area={id} />
  return <RequestSettingsPanel />
}

export function RequestSettings() {
  const area = useParams().area
  const navigate = useNavigate()
  if (!TABS.some((t) => t.id === area)) return <Navigate to={`${REQUESTS_SETTINGS}/general`} replace />
  const toggle = <SettingsToggle open page={REQUESTS_PATH} settings={REQUESTS_SETTINGS} title="Requests settings" />
  return (
    <div className="list-page page-head settings-page kow-set-page acquisition-page">
      <PageHeader title="Requests" {...pageLead('requests.settings')} actions={toggle} phoneActions={<SectionGear page={REQUESTS_PATH} />} />
      <SettingsTabs label="Requests settings" tabs={TABS} tab={area!} onChange={(id) => navigate(`${REQUESTS_SETTINGS}/${id}`, { replace: true })}>
        {(panel) => <SettingsArea area={panel} tab={panel}>{(id) => <TabBody id={id} />}</SettingsArea>}
      </SettingsTabs>
    </div>
  )
}
