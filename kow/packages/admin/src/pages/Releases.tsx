/* The Releases page: search the indexers for a release and see how the rules judge it. The rules (profiles,
   formats, sizes) are its settings view, in ReleaseSettings. */
import { RELEASES_PATH, RELEASES_SETTINGS } from '../components/navItems'
import { SettingsToggle } from '../components/SettingsToggle'
import { SearchPanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'

/** Search for a release, see each verdict, and grab one. */
export function Releases() {
  return (
    <div className="list-page page-head acquisition-page">
      <div className="title-row">
        <h1>Releases</h1>
        <SettingsToggle open={false} page={RELEASES_PATH} settings={RELEASES_SETTINGS} title="Releases settings" />
      </div>
      <p className="acq-lead">Search the indexers yourself. Every release shows if it is accepted and why not. The rules are in Settings.</p>
      <SearchPanel />
    </div>
  )
}
