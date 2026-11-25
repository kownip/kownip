/* The Releases page: search the indexers for a release and see how the rules judge it. The rules (profiles,
   formats, sizes) are its other pages, in ReleaseSettings.tsx. */
import { RELEASES_PATH } from '../components/navItems'
import { SectionNav } from '../components/SectionNav'
import { SearchPanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'
import { PageLead } from '../components/PageLead'

/** Search for a release, see each verdict, and grab one. */
export function Releases() {
  return (
    <div className="list-page page-head acquisition-page">
      <div className="title-row">
        <h1>Releases</h1>
      </div>
      <PageLead id="releases.search" />
      <SectionNav page={RELEASES_PATH} />
      <SearchPanel />
    </div>
  )
}
