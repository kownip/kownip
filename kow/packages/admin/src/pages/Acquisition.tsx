import { useState } from 'react'
import { useSearchParams } from 'react-router'
import { AddIcon, ErrorIcon, PencilIcon, SkeletonBar, Surface, Tabs, tabPanelId, useToast } from '@kow/shared'
import { FormSection } from '../components/FormSection'
import { useQualities, useQualityProfiles } from '../api/quality'
import { fromProfile, summary } from './acquisitionModel'
import { ProfileDrawer } from '../components/ProfileDrawer'
import { SizeRow } from '../components/SizeRow'
import './pages.css'
import './Acquisition.css'

const AREAS = [
  { id: 'profiles', label: 'Profiles' },
  { id: 'sizes', label: 'Sizes' },
]

/** What the drawer is open for: a new profile, or one profile by id. */
type Open = { id?: string } | null

/** Quality profiles and file-size limits: the rules moss will use to pick a release. */
export function Acquisition() {
  const toast = useToast()
  const [params, setParams] = useSearchParams()
  const area = AREAS.some((a) => a.id === params.get('area')) ? params.get('area')! : 'profiles'
  const qualitiesQ = useQualities()
  const profilesQ = useQualityProfiles()
  const [open, setOpen] = useState<Open>(null)

  const qualities = qualitiesQ.data?.items ?? []
  const profiles = profilesQ.data?.items ?? []
  const nameOf = (key: string) => qualities.find((q) => q.key === key)?.name ?? key
  const editing = open?.id ? profiles.find((p) => p.id === open.id) : undefined

  const loading = qualitiesQ.isPending || profilesQ.isPending
  const failed = (qualitiesQ.isError && !qualitiesQ.data) || (profilesQ.isError && !profilesQ.data)
  const retry = () => { void qualitiesQ.refetch(); void profilesQ.refetch() }

  const lead = area === 'profiles'
    ? 'A profile says which qualities moss accepts and when a better file replaces the one you have.'
    : 'Size limits reject a release that is too small or too large for its quality.'

  return (
    <div className="list-page page-head acquisition-page">
      <div className="title-row">
        <h1>Acquisition</h1>
      </div>
      <p className="acq-lead">{lead}</p>

      {loading ? (
        <FormSection id="acq-loading" title={area === 'sizes' ? 'File sizes' : 'Quality profiles'} about={lead}>
          <Surface variant="panel" as="ul" className="acq-profiles" aria-label="Loading">
            {[0, 1, 2].map((row) => (
              <li key={row} className="acq-profile">
                <div className="acq-profile-text">
                  <SkeletonBar width={120} />
                  <SkeletonBar width="70%" />
                </div>
              </li>
            ))}
          </Surface>
        </FormSection>
      ) : failed ? (
        <Surface variant="panel" aria-label="Acquisition">
          <div className="err" role="alert">
            <ErrorIcon />
            <span>Couldn't load quality profiles. Is moss running?</span>
            <button className="btn text" type="button" onClick={retry}>Retry</button>
          </div>
        </Surface>
      ) : (
        <>
          <div className="acq-tabbar">
            <Tabs label="Acquisition areas" tabs={AREAS} value={area} onChange={(id) => setParams({ area: id }, { replace: true })} />
          </div>
          <div role="tabpanel" id={tabPanelId(area)} aria-labelledby={`tab-${area}`}>
            {area === 'profiles' ? (
              <FormSection
                id="acq-profiles"
                title="Quality profiles"
                about="List the qualities to accept, best first. Pick a cutoff. Once a file reaches it, moss stops looking for a better one."
              >
                <div className="acq-actions">
                  <button type="button" className="btn" onClick={() => setOpen({})}>
                    <AddIcon /> Add profile
                  </button>
                </div>
                {profiles.length === 0 ? (
                  <div className="empty">
                    <span>No profiles yet. Add one to set which qualities moss accepts.</span>
                  </div>
                ) : (
                  <Surface variant="panel" as="ul" className="acq-profiles" aria-label="Quality profiles">
                    {profiles.map((profile) => (
                      <li key={profile.id} className="acq-profile">
                        <div className="acq-profile-text">
                          <span className="acq-profile-name">{profile.name}</span>
                          <span className="acq-profile-desc">{summary(fromProfile(profile), nameOf)}</span>
                        </div>
                        <button type="button" className="icon-btn" aria-label={`Edit ${profile.name}`} onClick={() => setOpen({ id: profile.id })}>
                          <PencilIcon />
                        </button>
                      </li>
                    ))}
                  </Surface>
                )}
              </FormSection>
            ) : (
              <FormSection
                id="acq-sizes"
                title="File sizes"
                about="Limits in megabytes per minute of runtime. A season pack counts every episode. A file with no known size always passes."
              >
                <Surface variant="panel" as="ul" className="acq-sizes" aria-label="File size limits">
                  {[...qualities].reverse().map((quality) => (
                    <SizeRow key={quality.key} quality={quality} onSaved={toast} />
                  ))}
                </Surface>
              </FormSection>
            )}
          </div>
        </>
      )}

      {open && (open.id === undefined || editing) && (
        <ProfileDrawer
          key={open.id ?? 'new'}
          profile={editing}
          qualities={qualities}
          onClose={() => setOpen(null)}
          onSaved={(message) => { setOpen(null); toast(message) }}
        />
      )}
    </div>
  )
}
