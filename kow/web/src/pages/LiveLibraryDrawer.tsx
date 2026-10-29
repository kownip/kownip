import { useId, useState, type FormEvent } from 'react'
import type { Job, Library, LibraryCounts } from '../api/client'
import { mutationMessage, useUpdateLibrary } from '../api/hooks'
import { Drawer } from '../components/Drawer'
import { Dash, StatusPill } from './LibraryStatus'
import {
  formatInterval,
  INTERVAL_OPTIONS,
  KIND_LABEL,
  statusOf,
  when,
} from './librariesModel'

const num = (n: number) => n.toLocaleString('en-GB')
const SIZE_NOTE = 'moss does not report library size yet'
const SHOW_NOTE = 'moss does not report library size or season counts yet'
const NO_COUNTS = 'Counts are unavailable right now.'

interface LibraryInfoDrawerProps {
  library: Library
  jobs: Job[]
  /** The latest finished scan for this library, when one exists. */
  scan: Job | undefined
  counts: LibraryCounts | undefined
  now: Date
  onClose: () => void
}

/** Read-only information about a library: the facts moss knows and the counts it reports. Failed
    files and jobs are already in the page's Activity panel, so they are not repeated here. */
export function LibraryInfoDrawer({ library, jobs, scan, counts, now, onClose }: LibraryInfoDrawerProps) {
  const state = statusOf(library, jobs, scan)
  const running = jobs.find((j) => j.key === library.id && j.state === 'running')
  const note = library.kind === 'movies' ? SIZE_NOTE : SHOW_NOTE

  const stat = (label: string, value: number | undefined) => (
    <div key={label}>
      <span className="s-label">{label}</span>
      <span className="s-value">
        {value === undefined ? <Dash title={counts ? note : NO_COUNTS} /> : num(value)}
      </span>
    </div>
  )
  const stats = library.kind === 'movies'
    ? [
        stat('Movies', counts?.movies),
        stat('Files', counts?.files),
        stat('Unmatched', counts?.unmatched),
        stat('Not probed', counts?.unprobed),
      ]
    : [
        stat('Series', counts?.series),
        stat('Episodes', counts?.episodes),
        stat('Files', counts?.files),
        stat('Unmatched', counts?.unmatched),
        stat('Not probed', counts?.unprobed),
      ]

  return (
    <Drawer title={library.name} onClose={onClose}>
      <section className="drawer-section">
        <h3>Details</h3>
        <dl className="facts">
          <div><dt>Kind</dt><dd>{KIND_LABEL[library.kind]}</dd></div>
          <div><dt>Root path</dt><dd className="mono">{library.root_path}</dd></div>
          <div><dt>Scan interval</dt><dd>{formatInterval(library.scan_interval_s)}</dd></div>
          <div><dt>Last scan</dt><dd>{library.last_scan_at ? when(library.last_scan_at, now) : 'Never'}</dd></div>
          <div><dt>Created</dt><dd>{when(library.created_at, now)}</dd></div>
          <div><dt>Storage type</dt><dd>{library.storage_type}</dd></div>
          <div><dt>State</dt><dd><StatusPill kind={state} job={running} /></dd></div>
        </dl>
      </section>

      <section className="drawer-section">
        <h3>Counts</h3>
        <div className="stats">{stats}</div>
        <p className="drawer-note">{counts ? `${note}.` : NO_COUNTS}</p>
      </section>
    </Drawer>
  )
}

interface LibraryEditDrawerProps {
  library: Library
  onClose: () => void
}

/** Edit a library: only what can be changed, plus the kind and root path read-only because moss
    fixes them at creation. Removing a library is a row-menu action, never an edit. */
export function LibraryEditDrawer({ library, onClose }: LibraryEditDrawerProps) {
  const update = useUpdateLibrary()
  const noteId = useId()
  const [saved, setSaved] = useState(false)
  const [name, setName] = useState(library.name)
  const [scanIntervalS, setScanIntervalS] = useState(library.scan_interval_s)
  const [formError, setFormError] = useState<string>()

  const editError = update.isError ? mutationMessage(update.error, 'update') : undefined
  const error = formError ?? editError

  const clearErrors = () => {
    setFormError(undefined)
    setSaved(false)
    if (update.isError) update.reset()
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const trimmed = name.trim()
    if (!trimmed) {
      setFormError('Give the library a name.')
      return
    }
    if (trimmed.length > 200) {
      setFormError('Keep the name under 200 characters.')
      return
    }
    setFormError(undefined)
    update.mutate(
      { id: library.id, patch: { name: trimmed, scan_interval_s: scanIntervalS } },
      { onSuccess: () => setSaved(true) },
    )
  }

  return (
    <Drawer title={`Edit ${library.name}`} onClose={onClose}>
      <section className="drawer-section">
        <form className="edit-form" onSubmit={submit} aria-label={`Edit ${library.name}`}>
          <label>
            <span>Name</span>
            <input
              value={name}
              onChange={(e) => { setName(e.target.value); clearErrors() }}
              maxLength={200}
              autoComplete="off"
              data-autofocus
            />
          </label>
          <label>
            <span>Scan interval</span>
            <select
              value={scanIntervalS}
              onChange={(e) => { setScanIntervalS(Number(e.target.value)); clearErrors() }}
            >
              {INTERVAL_OPTIONS.map(([seconds, label]) => (
                <option key={seconds} value={seconds}>{label}</option>
              ))}
            </select>
          </label>
          <div className="field">
            <label>
              <span>Kind</span>
              <input value={KIND_LABEL[library.kind]} readOnly aria-describedby={noteId} />
            </label>
            <label>
              <span>Root path</span>
              <input value={library.root_path} readOnly aria-describedby={noteId} />
            </label>
            <span className="field-hint" id={noteId}>
              moss fixes the kind and root path at creation. To change them, remove the library and add it again.
            </span>
          </div>
          {error && <p className="form-error" role="alert">{error}</p>}
          <div className="edit-actions">
            <button className="btn primary" type="submit" disabled={update.isPending}>Save</button>
            {saved && <span className="saved" role="status">Saved</span>}
          </div>
        </form>
      </section>
    </Drawer>
  )
}
