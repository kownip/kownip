/* The Releases page: search the indexers for a release and see how the rules judge it. The rules (profiles,
   formats, sizes) are its other pages, in ReleaseSettings.tsx. */
import { PageHeader } from '@kow/shared'
import { RELEASES_PATH } from '../components/navItems'
import { SectionNav } from '../components/SectionNav'
import { SearchPanel } from './acquisition/SearchPanel'
import './pages.css'
import './Acquisition.css'
import { pageLead } from '../components/PageLead'

/** Search for a release, see each verdict, and grab one. */
export function Releases() {
  return (
    <div className="list-page page-head acquisition-page">
      <PageHeader title="Releases" {...pageLead('releases.search')} />
      <SectionNav page={RELEASES_PATH} />
      <SearchPanel />
    </div>
  )
}
