import { useState } from 'react'
import { useSearchParams } from 'react-router'
import { AddIcon, CloneIcon, ConfirmDialog, DownloadIcon, ErrorIcon, ResetIcon, SkeletonBar, Surface, Tabs, tabPanelId, useToast, useErrorToast, ErrorPanel } from '@kow/shared'
import { useQualities, useQualityProfiles, useResetQualityLimits } from '../api/quality'
import { useCustomFormats } from '../api/formats'
import { byName, cardChips, cardStatus, fromProfile } from './acquisitionModel'
import { conditionTitle, describe, fromFormat } from './formatModel'
import { FormatModal } from '../components/FormatModal'
import { ExportDialog } from '../components/FormatTransfer'
import { ProfileModal } from '../components/ProfileModal'
import { AddCard, SettingsCard, TipChip } from '../components/SettingsCard'
import { SizeRow } from '../components/SizeRow'
import { NamingPanel } from '../components/NamingPanel'
import { ActivityPanel, ClientsPanel, IndexersPanel, RequestsPanel, SearchPanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'

const AREAS = [
  { id: 'profiles', label: 'Profiles' },
  { id: 'formats', label: 'Formats' },
  { id: 'sizes', label: 'Sizes' },
  { id: 'naming', label: 'Naming' },
  { id: 'indexers', label: 'Indexers' },
  { id: 'clients', label: 'Download clients' },
  { id: 'search', label: 'Search' },
  { id: 'activity', label: 'Activity' },
  { id: 'requests', label: 'Requests' },
]

/** The tabs that find and fetch releases; they do not wait for the quality lists. */
const DOWNLOAD_AREAS = new Set(['indexers', 'clients', 'search', 'activity', 'requests'])

const LEADS: Record<string, string> = {
  indexers: 'An indexer lists releases. kownip asks every enabled indexer when it searches.',
  clients: 'A download client gets the release that kownip picks. kownip follows the download and adds the files to the library when it is done.',
  search: 'Search the indexers yourself. Every release shows if it is accepted and why not.',
  activity: 'The releases sent to a download client, and the releases that failed. kownip does not grab a blocked release again.',
  requests: 'Titles that people asked for. kownip searches for a request when it is approved, and again later while nothing is found.',
}

const CUTOFF_TIP = 'Upgrade until this quality is met or exceeded.'

/** What the dialog is open for: a new profile, a copy of one (`cloneId`), or one profile by id. */
type Open = { id?: string; cloneId?: string } | null

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`

/** Quality profiles, custom formats, file-size limits and file naming: the rules moss uses to pick and name a release. */
export function Acquisition() {
  const toast = useToast()
  const showError = useErrorToast()
  const [params, setParams] = useSearchParams()
  const area = AREAS.some((a) => a.id === params.get('area')) ? params.get('area')! : 'profiles'
  const qualitiesQ = useQualities()
  const profilesQ = useQualityProfiles()
  const formatsQ = useCustomFormats()
  const [open, setOpen] = useState<Open>(null)
  const [openFormat, setOpenFormat] = useState<Open>(null)

  const qualities = qualitiesQ.data?.items ?? []
  const profiles = profilesQ.data?.items ?? []
  const nameOf = (key: string) => qualities.find((q) => q.key === key)?.name ?? key
  const formats = formatsQ.data?.items ?? []
  const editing = open?.id ? profiles.find((p) => p.id === open.id) : undefined
  const cloning = open?.cloneId ? profiles.find((p) => p.id === open.cloneId) : undefined
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set())
  const editingFormat = openFormat?.id ? formats.find((f) => f.id === openFormat.id) : undefined
  const cloningFormat = openFormat?.cloneId ? formats.find((f) => f.id === openFormat.cloneId) : undefined
  const [exportId, setExportId] = useState<string>()
  const resetLimits = useResetQualityLimits()
  const [resettingAll, setResettingAll] = useState(false)
  const exporting = exportId ? formats.find((f) => f.id === exportId) : undefined

  const customized = qualities.filter((q) => q.customized)
  const resetAll = async () => {
    try {
      for (const quality of customized) await resetLimits.mutateAsync(quality.key)
      toast('Reset every size to its default.')
    } catch (err) {
      showError(err, "Couldn't reset every size")
    }
    setResettingAll(false)
  }

  const loading = qualitiesQ.isPending || profilesQ.isPending
  const failed = (qualitiesQ.isError && !qualitiesQ.data) || (profilesQ.isError && !profilesQ.data)
  const retry = () => { void qualitiesQ.refetch(); void profilesQ.refetch() }

  const lead = LEADS[area] ?? (area === 'profiles'
    ? 'A profile says which qualities kownip accepts and when a better file replaces the one you have.'
    : area === 'formats'
      ? 'A custom format tests a release name, its size and its other facts. A profile gives each format a score.'
      : area === 'sizes'
        ? 'Size limits reject a release that is too small or too large for its quality.'
        : 'The formats that name movie and episode files and their folders. A library is renamed from its menu on the Library page.')

  return (
    <div className="list-page page-head acquisition-page">
      <div className="title-row">
        <h1>Acquisition</h1>
      </div>
      <p className="acq-lead">{lead}</p>

      {DOWNLOAD_AREAS.has(area) ? (
        <>
          <div className="acq-tabbar">
            <Tabs label="Acquisition areas" tabs={AREAS} value={area} onChange={(id) => setParams({ area: id }, { replace: true })} />
          </div>
          <div role="tabpanel" id={tabPanelId(area)} aria-labelledby={`tab-${area}`}>
            {area === 'indexers' ? <IndexersPanel /> : area === 'clients' ? <ClientsPanel /> : area === 'search' ? <SearchPanel /> : area === 'activity' ? <ActivityPanel /> : <RequestsPanel />}
          </div>
        </>
      ) : loading ? (
        <ul className="acq-cards" aria-label="Loading">
          {[0, 1, 2].map((card) => (
            <li key={card} className="settings-card">
              <SkeletonBar width={120} />
              <SkeletonBar width="80%" />
            </li>
          ))}
        </ul>
      ) : failed ? (
        <section aria-label="Acquisition">
          <ErrorPanel error={qualitiesQ.error ?? profilesQ.error} title="Couldn't load the quality profiles" onRetry={retry} />
        </section>
      ) : (
        <>
          <div className="acq-tabbar">
            <Tabs label="Acquisition areas" tabs={AREAS} value={area} onChange={(id) => setParams({ area: id }, { replace: true })} />
            {area === 'sizes' && (
              <button type="button" className="btn acq-reset-all" disabled={customized.length === 0} onClick={() => setResettingAll(true)}>
                <ResetIcon /> Reset all
              </button>
            )}
          </div>
          <div role="tabpanel" id={tabPanelId(area)} aria-labelledby={`tab-${area}`}>
            {area === 'profiles' ? (
              <ul className="acq-cards" aria-label="Quality profiles">
                {byName(profiles).map((profile) => {
                  const draft = fromProfile(profile)
                  const status = cardStatus(draft, nameOf)
                  const { chips, hidden } = cardChips(draft, nameOf, expanded.has(profile.id))
                  return (
                    <SettingsCard
                      key={profile.id}
                      name={profile.name}
                      openLabel={`Edit ${profile.name}`}
                      onOpen={() => setOpen({ id: profile.id })}
                      actions={[{ label: `Clone ${profile.name}`, icon: <CloneIcon />, onPress: () => setOpen({ cloneId: profile.id }) }]}
                      status={{
                        dot: status.active ? 'active' : 'muted',
                        segments: [status.upgrades, status.cutoff ? <>Cutoff <strong>{status.cutoff}</strong></> : null],
                      }}
                    >
                      <span className="card-chips">
                        {chips.length === 0 && <span className="card-empty">No quality is allowed.</span>}
                        {chips.map((chip) => chip.members.length > 0 ? (
                          <TipChip key={chip.key} label={chip.label} count={chip.members.length} members={chip.members} cutoff={chip.cutoff} title={chip.cutoff ? CUTOFF_TIP : undefined} />
                        ) : (
                          <span key={chip.key} className="card-chip" data-cutoff={chip.cutoff || undefined} title={chip.cutoff ? CUTOFF_TIP : undefined}>
                            <span className="card-chip-text">{chip.label}</span>
                          </span>
                        ))}
                        {hidden > 0 && (
                          <button type="button" className="card-more" onClick={() => setExpanded(new Set(expanded).add(profile.id))}>Show {hidden} more</button>
                        )}
                      </span>
                    </SettingsCard>
                  )
                })}
                <AddCard label="Add profile" icon={<AddIcon />} onPress={() => setOpen({})} />
              </ul>
            ) : area === 'formats' ? (
              formatsQ.isPending ? (
                <ul className="acq-cards" aria-label="Loading">
                  {[0, 1].map((card) => (
                    <li key={card} className="settings-card">
                      <SkeletonBar width={120} />
                      <SkeletonBar width="80%" />
                    </li>
                  ))}
                </ul>
              ) : formatsQ.isError && !formatsQ.data ? (
                <div className="err" role="alert">
                  <ErrorIcon />
                  <span>Couldn't load custom formats.</span>
                  <button className="btn text" type="button" onClick={() => void formatsQ.refetch()}>Retry</button>
                </div>
              ) : (
                <ul className="acq-cards" aria-label="Custom formats">
                  {byName(formats).map((format) => {
                    const conditions = fromFormat(format).conditions
                    return (
                      <SettingsCard
                        key={format.id}
                        name={format.name}
                        openLabel={`Edit ${format.name}`}
                        onOpen={() => setOpenFormat({ id: format.id })}
                        actions={[
                          { label: `Clone ${format.name}`, icon: <CloneIcon />, onPress: () => setOpenFormat({ cloneId: format.id }) },
                          { label: `Export ${format.name}`, icon: <DownloadIcon />, onPress: () => setExportId(format.id) },
                        ]}
                        status={{ dot: conditions.length > 0 ? 'active' : 'muted', segments: [plural(conditions.length, 'condition')] }}
                      >
                        <span className="card-chips">
                          {conditions.map((condition) => (
                            <span key={condition.key} className="card-chip" title={describe(condition)} data-kind={condition.negate ? 'negate' : condition.required ? 'required' : undefined}>
                              <span className="card-chip-text">{conditionTitle(condition)}</span>
                            </span>
                          ))}
                        </span>
                      </SettingsCard>
                    )
                  })}
                  <AddCard label="Add format" icon={<AddIcon />} onPress={() => setOpenFormat({})} />
                </ul>
              )
            ) : area === 'naming' ? (
              <NamingPanel />
            ) : (
              <>
              <Surface variant="panel" className="acq-sizes-panel">
                <div className="size-head" aria-hidden="true">
                  <span>Quality and title</span>
                  <span>Size per minute of runtime</span>
                  <span>Minimum</span>
                  <span>Preferred</span>
                  <span>Maximum</span>
                  <span />
                </div>
                <ul className="acq-sizes" aria-label="File size limits">
                  {[...qualities].reverse().map((quality) => (
                    <SizeRow key={quality.key} quality={quality} onSaved={toast} />
                  ))}
                </ul>
              </Surface>
              <p className="acq-sizes-help">Each limit is for one minute. kownip multiplies it by the runtime of the film or episode.</p>
              <p className="acq-sizes-help">A title is the name of the quality in file names, for the {'{Quality Title}'} and {'{Quality Full}'} tokens.</p>
              </>
            )}
          </div>
        </>
      )}

      {open && (open.id === undefined || editing) && (open.cloneId === undefined || cloning) && (
        <ProfileModal
          key={open.id ?? (open.cloneId ? `copy-${open.cloneId}` : 'new')}
          profile={editing}
          clone={cloning}
          qualities={qualities}
          formats={formats}
          onClose={() => setOpen(null)}
          onSaved={(message) => { setOpen(null); toast(message) }}
        />
      )}

      {resettingAll && (
        <ConfirmDialog
          tone="danger"
          layer="page"
          title="Reset every size?"
          confirmLabel="Reset all"
          pendingLabel="Resetting…"
          pending={resetLimits.isPending}
          onConfirm={() => void resetAll()}
          onCancel={() => setResettingAll(false)}
        >
          <p>Every size you changed goes back to its default. This cannot be undone.</p>
        </ConfirmDialog>
      )}

      {exporting && <ExportDialog format={exporting} onClose={() => setExportId(undefined)} onCopied={toast} />}

      {openFormat && (openFormat.id === undefined || editingFormat) && (openFormat.cloneId === undefined || cloningFormat) && (
        <FormatModal
          key={openFormat.id ?? (openFormat.cloneId ? `copy-${openFormat.cloneId}` : 'new')}
          format={editingFormat}
          clone={cloningFormat}
          onClose={() => setOpenFormat(null)}
          onSaved={(message) => { setOpenFormat(null); toast(message) }}
        />
      )}
    </div>
  )
}
