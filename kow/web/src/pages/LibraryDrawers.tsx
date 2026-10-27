import { useEffect, useId, useRef, useState, type ReactNode } from 'react'
import { ConfirmDialog, Drawer } from '../components/Drawer'
import {
  INTERVAL_OPTIONS,
  LANGUAGE_OPTIONS,
  UNMATCHED_OPTIONS,
  formatSize,
  libraryJobs,
  libraryState,
  removeLibrary,
  setSetting,
  updateLibrary,
  useMockStore,
  type LibraryKind,
  type MockJob,
  type MockLibrary,
  type MockSettings,
} from '../mock/libraryStore'
import { formatInterval, when } from './librariesModel'
import { JobPill, LibraryPill } from './LibraryTable'

const num = (n: number) => n.toLocaleString('en-GB')

interface LibraryDrawerProps {
  library: MockLibrary
  jobs: MockJob[]
  now: Date
  /** Opened from the row menu: land on the edit form, or open the remove confirmation. */
  initialSection?: 'edit' | 'remove'
  onClose: () => void
}

export function LibraryDrawer({ library, jobs, now, initialSection, onClose }: LibraryDrawerProps) {
  const [confirming, setConfirming] = useState(initialSection === 'remove')
  const [saved, setSaved] = useState(false)
  const [name, setName] = useState(library.name)
  const [kind, setKind] = useState<LibraryKind>(library.kind)
  const [rootPath, setRootPath] = useState(library.rootPath)
  const [scanIntervalS, setScanIntervalS] = useState(library.scanIntervalS)
  const edit = useRef<HTMLElement>(null)

  useEffect(() => {
    if (initialSection === 'edit') edit.current?.scrollIntoView?.({ block: 'start' })
  }, [initialSection])

  const state = libraryState(library, jobs)
  const libJobs = libraryJobs(library.id, jobs)
  const counts = library.counts
  const stats: [string, string][] =
    library.kind === 'movies'
      ? [
          ['Items', num(counts.items ?? 0)],
          ['Unmatched', num(library.unmatched)],
          ['Not probed', num(library.notProbed)],
          ['Size', formatSize(library.sizeBytes)],
        ]
      : [
          ['Series', num(counts.series ?? 0)],
          ['Seasons', num(counts.seasons ?? 0)],
          ['Episodes', num(counts.episodes ?? 0)],
          ['Unmatched', num(library.unmatched)],
          ['Size', formatSize(library.sizeBytes)],
        ]

  return (
    <Drawer
      title={library.name}
      onClose={onClose}
      overlay={
        confirming ? (
          <ConfirmDialog
            title={`Remove ${library.name}?`}
            confirmLabel="Remove library"
            onConfirm={() => {
              removeLibrary(library.id)
              onClose()
            }}
            onCancel={() => setConfirming(false)}
          >
            This removes the library and its job history from KOW. The files on disk stay where they are.
          </ConfirmDialog>
        ) : null
      }
    >
      <section className="drawer-section">
        <h3>Details</h3>
        <dl className="facts">
          <div><dt>Kind</dt><dd>{library.kind === 'movies' ? 'Movies' : 'Shows'}</dd></div>
          <div><dt>Root path</dt><dd className="mono">{library.rootPath}</dd></div>
          <div><dt>Scan interval</dt><dd>{formatInterval(library.scanIntervalS)}</dd></div>
          <div><dt>Last scan</dt><dd>{library.lastScanAt ? when(library.lastScanAt, now) : 'Never'}</dd></div>
          <div><dt>State</dt><dd><LibraryPill state={state} /></dd></div>
        </dl>
      </section>

      <section className="drawer-section">
        <h3>Counts <span className="mock-tag">Mock</span></h3>
        <div className="stats">
          {stats.map(([label, value]) => (
            <div key={label}>
              <span className="s-label">{label}</span>
              <span className="s-value">{value}</span>
            </div>
          ))}
        </div>
      </section>

      <section className="drawer-section">
        <h3>Failed files</h3>
        {library.failed.length > 0 ? (
          <ul className="failed-list">
            {library.failed.map((f) => (
              <li key={f.path}>
                <span className="mono">{f.path}</span>
                <span className="m">{f.message}</span>
              </li>
            ))}
          </ul>
        ) : (
          <p className="drawer-empty">No failed files</p>
        )}
      </section>

      <section className="drawer-section">
        <h3>Jobs</h3>
        {libJobs.length > 0 ? (
          <ul className="job-list">
            {libJobs.map((job) => (
              <li key={job.id}>
                <div>
                  <span>{job.kind === 'scan' ? 'Scan' : 'Metadata refresh'}</span>
                  <span className="s">{jobTime(job, now)}</span>
                  {job.error && <span className="e">{job.error}</span>}
                </div>
                <JobPill job={job} />
              </li>
            ))}
          </ul>
        ) : (
          <p className="drawer-empty">No jobs yet</p>
        )}
      </section>

      <section className="drawer-section" ref={edit}>
        <h3>Edit</h3>
        <form
          className="edit-form"
          onSubmit={(e) => {
            e.preventDefault()
            updateLibrary(library.id, { name, kind, rootPath, scanIntervalS })
            setSaved(true)
          }}
        >
          <label>
            <span>Name</span>
            <input
              value={name}
              onChange={(e) => { setName(e.target.value); setSaved(false) }}
              data-autofocus={initialSection === 'edit' ? '' : undefined}
            />
          </label>
          <label>
            <span>Kind</span>
            <select value={kind} onChange={(e) => { setKind(e.target.value as LibraryKind); setSaved(false) }}>
              <option value="movies">Movies</option>
              <option value="shows">Shows</option>
            </select>
          </label>
          <label>
            <span>Root path</span>
            <input value={rootPath} onChange={(e) => { setRootPath(e.target.value); setSaved(false) }} />
          </label>
          <label>
            <span>Scan interval</span>
            <select
              value={scanIntervalS}
              onChange={(e) => { setScanIntervalS(Number(e.target.value)); setSaved(false) }}
            >
              {INTERVAL_OPTIONS.map(([seconds, label]) => (
                <option key={seconds} value={seconds}>{label}</option>
              ))}
            </select>
          </label>
          <div className="edit-actions">
            <button className="btn primary" type="submit">Save</button>
            {saved && <span className="saved" role="status">Saved</span>}
          </div>
        </form>
      </section>

      <section className="drawer-section">
        <h3>Remove</h3>
        <p className="drawer-note">
          The library and its job history leave KOW. The files on disk stay where they are.
        </p>
        <button className="btn danger" type="button" onClick={() => setConfirming(true)}>Remove library</button>
      </section>
    </Drawer>
  )
}

function jobTime(job: MockJob, now: Date): string {
  if (job.state === 'running' && job.startedAt) return `Started ${when(job.startedAt, now)}`
  if (job.state === 'queued') return `Queued ${when(job.createdAt, now)}`
  if (job.finishedAt) return `Finished ${when(job.finishedAt, now)}`
  return `Created ${when(job.createdAt, now)}`
}

interface SettingAria {
  labelId: string
  descId: string
}

interface SettingDef {
  label: string
  description: string
  control: (settings: MockSettings, aria: SettingAria) => ReactNode
}

const switchControl =
  (key: 'scanOnStartup' | 'periodicMetadataRefresh' | 'notifyOnFailedFiles' | 'showSpecials') =>
  (settings: MockSettings, aria: SettingAria) => (
    <button
      type="button"
      role="switch"
      className="switch"
      aria-checked={settings[key]}
      aria-labelledby={aria.labelId}
      aria-describedby={aria.descId}
      onClick={() => setSetting(key, !settings[key])}
    >
      <span />
    </button>
  )

const SETTINGS: SettingDef[] = [
  {
    label: 'Default scan interval',
    description: 'Used for new libraries and for any library without an interval of its own.',
    control: (settings, aria) => (
      <select
        aria-labelledby={aria.labelId}
        aria-describedby={aria.descId}
        value={settings.defaultScanIntervalS}
        onChange={(e) => setSetting('defaultScanIntervalS', Number(e.target.value))}
      >
        {INTERVAL_OPTIONS.map(([seconds, label]) => (
          <option key={seconds} value={seconds}>{label}</option>
        ))}
      </select>
    ),
  },
  {
    label: 'Scan on startup',
    description: 'Scan every library once when the server starts.',
    control: switchControl('scanOnStartup'),
  },
  {
    label: 'Periodic metadata refresh',
    description: 'Refresh artwork and re-match unmatched items on a timer.',
    control: switchControl('periodicMetadataRefresh'),
  },
  {
    label: 'Metadata language',
    description: 'Preferred language for titles, summaries and artwork.',
    control: (settings, aria) => (
      <select
        aria-labelledby={aria.labelId}
        aria-describedby={aria.descId}
        value={settings.metadataLanguage}
        onChange={(e) => setSetting('metadataLanguage', e.target.value as MockSettings['metadataLanguage'])}
      >
        {LANGUAGE_OPTIONS.map((code) => <option key={code} value={code}>{code}</option>)}
      </select>
    ),
  },
  {
    label: 'Probe concurrency',
    description: 'Files read at once during the probing phase, from 1 to 16.',
    control: (settings, aria) => (
      <input
        type="number"
        min={1}
        max={16}
        aria-labelledby={aria.labelId}
        aria-describedby={aria.descId}
        value={settings.probeConcurrency}
        onChange={(e) =>
          setSetting('probeConcurrency', Math.min(16, Math.max(1, Number(e.target.value) || 1)))
        }
      />
    ),
  },
  {
    label: 'Image cache size',
    description: 'Disk space for cached artwork, in MB.',
    control: (settings, aria) => (
      <input
        type="number"
        min={0}
        aria-labelledby={aria.labelId}
        aria-describedby={aria.descId}
        value={settings.imageCacheMb}
        onChange={(e) => setSetting('imageCacheMb', Math.max(0, Number(e.target.value) || 0))}
      />
    ),
  },
  {
    label: 'Delete missing files after',
    description: 'Days before a file missing from disk leaves the library. 0 keeps it.',
    control: (settings, aria) => (
      <input
        type="number"
        min={0}
        aria-labelledby={aria.labelId}
        aria-describedby={aria.descId}
        value={settings.deleteMissingDays}
        onChange={(e) => setSetting('deleteMissingDays', Math.max(0, Number(e.target.value) || 0))}
      />
    ),
  },
  {
    label: 'Unmatched items',
    description: 'Where items whose metadata never matched are shown.',
    control: (settings, aria) => (
      <select
        aria-labelledby={aria.labelId}
        aria-describedby={aria.descId}
        value={settings.unmatchedItems}
        onChange={(e) => setSetting('unmatchedItems', e.target.value as MockSettings['unmatchedItems'])}
      >
        {UNMATCHED_OPTIONS.map(([value, label]) => (
          <option key={value} value={value}>{label}</option>
        ))}
      </select>
    ),
  },
  {
    label: 'Notify when a scan has failed files',
    description: 'Raise a notice at the end of any scan that skipped files.',
    control: switchControl('notifyOnFailedFiles'),
  },
  {
    label: 'Show specials under seasons',
    description: 'List specials inside their season instead of a separate group.',
    control: switchControl('showSpecials'),
  },
]

function SettingRow({
  label,
  description,
  control,
}: {
  label: string
  description: string
  control: (aria: SettingAria) => ReactNode
}) {
  const id = useId()
  const labelId = `${id}-label`
  const descId = `${id}-desc`
  return (
    <li className="setting">
      <div className="setting-text">
        <span className="setting-label" id={labelId}>{label}</span>
        <span className="mock-badge">Not supported by moss yet</span>
        <p className="setting-desc" id={descId}>{description}</p>
      </div>
      <div className="setting-control">{control({ labelId, descId })}</div>
    </li>
  )
}

export function SettingsDrawer({ onClose }: { onClose: () => void }) {
  const settings = useMockStore().settings
  return (
    <Drawer title="Library settings" onClose={onClose}>
      <ul className="settings-list">
        {SETTINGS.map((def) => (
          <SettingRow
            key={def.label}
            label={def.label}
            description={def.description}
            control={(aria) => def.control(settings, aria)}
          />
        ))}
      </ul>
    </Drawer>
  )
}
