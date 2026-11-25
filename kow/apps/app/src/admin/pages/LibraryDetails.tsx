import { Fragment, type ReactNode } from 'react'
import type { Job, LibraryCounts } from '../api/client'
import { isActiveState, useUpdateLibrary } from '../api/hooks'
import { LibraryIcon, PencilIcon, RefreshIcon, ScanIcon, Switch } from '@kow/shared'
import { Dash, StatusPill } from './LibraryStatus'
import { KIND_LABEL, formatBytes, isScanResult, scheduleOf, when, type LibraryRow } from './librariesModel'
import { ScheduleInput } from '../components/ScheduleInput'
import './LibraryDetails.css'

const num = (n: number) => n.toLocaleString('en-GB')
const NO_COUNTS = 'Counts are unavailable right now.'

/** A path that wraps after a slash, not in the middle of a word. */
const breakable = (path: string) =>
  path.split('/').map((part, i, all) => <Fragment key={i}>{part}{i < all.length - 1 && <>/<wbr /></>}</Fragment>)

export interface LibraryDetailsProps {
  row: LibraryRow
  counts: LibraryCounts | undefined
  jobs: Job[]
  now: Date
  onOpen: (id: string) => void
  onScan: (id: string) => void
  onRefreshMetadata: (id: string) => void
  onEdit: (id: string) => void
  /** The phone's bottom sheet: action tiles first, then the counts and two grouped lists. */
  sheet?: boolean
}

function statusNotes(row: LibraryRow, counts: LibraryCounts | undefined, jobs: Job[]) {
  const notes: string[] = []
  for (const job of jobs) {
    if (job.key !== row.lib.id || job.kind === 'reindex' || !isActiveState(job.state)) continue
    const label = job.kind === 'scan' ? 'Scan' : 'Metadata refresh'
    notes.push(`${label} is ${job.state}.`)
  }

  const result = row.scan?.result
  const failed = isScanResult(result) ? result.failed_total ?? result.failed.length : 0
  if (!row.lib.last_scan_at) notes.push('This library has never been scanned.')
  if (failed) notes.push(`The last scan failed to process ${num(failed)} ${failed === 1 ? 'file' : 'files'}.`)
  if (!counts) notes.push(NO_COUNTS)
  if (counts?.unmatched) notes.push(`${num(counts.unmatched)} ${counts.unmatched === 1 ? 'item has' : 'items have'} no metadata match.`)
  if (counts?.unprobed) notes.push(`${num(counts.unprobed)} ${counts.unprobed === 1 ? 'file needs' : 'files need'} probing.`)
  return notes
}

export function LibraryDetails({ row, counts, jobs, now, onOpen, onScan, onRefreshMetadata, onEdit, sheet = false }: LibraryDetailsProps) {
  const { lib } = row
  const update = useUpdateLibrary()
  const notes = statusNotes(row, counts, jobs)
  const metric = (label: string, value: number | undefined, text = value === undefined ? '' : num(value)) => (
    <div key={label}>
      <dt>{label}</dt>
      <dd>{value === undefined ? <Dash title={NO_COUNTS} /> : text}</dd>
    </div>
  )
  const check = (label: string, value: number | undefined, text = value === undefined ? '' : num(value)) => (
    <span key={label}>
      <b>{value === undefined ? <Dash title={NO_COUNTS} /> : text}</b> {label}
    </span>
  )
  const size = counts?.size_bytes === undefined ? '' : formatBytes(counts.size_bytes)
  const metrics = lib.kind === 'movies'
    ? [
        metric('Movies', counts?.movies),
        metric('Files', counts?.files),
        metric('Size', counts?.size_bytes, size),
      ]
    : [
        metric('Series', counts?.series),
        metric('Seasons', counts?.seasons),
        metric('Episodes', counts?.episodes),
        metric('Files', counts?.files),
        metric('Size', counts?.size_bytes, size),
      ]
  const schedule = (
    <ScheduleInput
      label="Scan schedule"
      allowManual
      value={scheduleOf(lib)}
      disabled={update.isPending}
      onChange={(text, valid) => { if (valid && text !== scheduleOf(lib)) update.mutate({ id: lib.id, patch: { scan_schedule: text } }) }}
    />
  )
  const metadataSwitch = (
    <Switch
      label="Automatically look up metadata"
      checked={lib.auto_metadata}
      disabled={update.isPending}
      onChange={(checked) => update.mutate({ id: lib.id, patch: { auto_metadata: checked } })}
    />
  )
  if (sheet) {
    const tile = (label: string, hint: string, icon: ReactNode, onClick: () => void, primary = false) => (
      <button type="button" className={`btn lib-tile${primary ? ' primary' : ''}`} onClick={onClick}>
        {icon}
        <span><b>{label}</b><small>{hint}</small></span>
      </button>
    )
    const chips = lib.kind === 'movies'
      ? [check('unmatched', counts?.unmatched), check('not probed', counts?.unprobed)]
      : [check('files', counts?.files), check('on disk', counts?.size_bytes, size), check('unmatched', counts?.unmatched), check('not probed', counts?.unprobed)]
    return (
      <div className="lib-details lib-sheet-body" role="group" aria-label={`${lib.name} details`}>
        <p className="lib-sheet-id">{KIND_LABEL[lib.kind]}<StatusPill kind={row.kind} job={row.running} /></p>
        <div className="lib-tiles">
          {tile('Scan library', lib.last_scan_at ? `Last: ${when(lib.last_scan_at, now)}` : 'Never scanned', <ScanIcon />, () => onScan(lib.id), true)}
          {tile('Refresh metadata', 'Match titles again', <RefreshIcon />, () => onRefreshMetadata(lib.id))}
          {tile('Open library', 'Browse titles', <LibraryIcon />, () => onOpen(lib.id))}
          {tile('Edit library', 'Name and folder', <PencilIcon />, () => onEdit(lib.id))}
        </div>
        <section className="lib-section" aria-labelledby={`${lib.id}-catalogue`}>
          <h3 id={`${lib.id}-catalogue`} className="sr">In this library</h3>
          <dl className="lib-metrics">{metrics.slice(0, 3)}</dl>
          <p className="lib-checks">{chips}</p>
        </section>
        {notes.length > 0 && (
          <ul className="lib-status-notes" aria-label="Library status">
            {notes.map((note, index) => <li key={index}>{note}</li>)}
          </ul>
        )}
        <section className="lib-section" aria-labelledby={`${lib.id}-schedule`}>
          <h3 id={`${lib.id}-schedule`} className="lib-cap">Schedule</h3>
          <ul className="lib-group" data-material="well">
            <li>{schedule}</li>
            <li>{metadataSwitch}</li>
          </ul>
        </section>
        <section className="lib-section" aria-labelledby={`${lib.id}-details`}>
          <h3 id={`${lib.id}-details`} className="lib-cap">Library</h3>
          <dl className="lib-group" data-material="well">
            <div><dt>Last scan</dt><dd>{lib.last_scan_at ? when(lib.last_scan_at, now) : 'Never'}</dd></div>
            <div><dt>Added</dt><dd>{when(lib.created_at, now)}</dd></div>
            <div><dt>Storage</dt><dd>{lib.storage_type}</dd></div>
            <div className="stack"><dt>Folder</dt><dd className="mono">{breakable(lib.root_path)}</dd></div>
          </dl>
        </section>
      </div>
    )
  }
  return (
    <div className="lib-details" role="group" aria-label={`${lib.name} details`}>
      <section className="lib-section" aria-labelledby={`${lib.id}-catalogue`}>
        <h3 id={`${lib.id}-catalogue`}>In this library</h3>
        <dl className="lib-metrics">{metrics}</dl>
        <p className="lib-checks">{check('unmatched', counts?.unmatched)}{check('not probed', counts?.unprobed)}</p>
      </section>
      {notes.length > 0 && (
        <ul className="lib-status-notes" aria-label="Library status">
          {notes.map((note, index) => <li key={index}>{note}</li>)}
        </ul>
      )}
      <div className="lib-split">
        <section className="lib-section" aria-labelledby={`${lib.id}-details`}>
          <h3 id={`${lib.id}-details`}>Library details</h3>
          <dl className="facts">
            <div><dt>Folder</dt><dd className="mono">{lib.root_path}</dd></div>
            <div><dt>Storage</dt><dd>{lib.storage_type}</dd></div>
            <div><dt>Added</dt><dd>{when(lib.created_at, now)}</dd></div>
            <div><dt>Last scan</dt><dd>{lib.last_scan_at ? when(lib.last_scan_at, now) : 'Never'}</dd></div>
          </dl>
        </section>
        <section className="lib-section lib-rail" aria-label="Scan and metadata">
          {schedule}
          {metadataSwitch}
        </section>
      </div>
      <div className="lib-actions">
        <div className="lib-actions-group">
          <button type="button" className="btn primary" onClick={() => onScan(lib.id)}><ScanIcon />Scan library</button>
          <button type="button" className="btn" onClick={() => onRefreshMetadata(lib.id)}><RefreshIcon />Refresh metadata</button>
        </div>
        <div className="lib-actions-group">
          <button type="button" className="btn" onClick={() => onOpen(lib.id)}>Open library</button>
          <button type="button" className="btn" onClick={() => onEdit(lib.id)}><PencilIcon />Edit library</button>
        </div>
      </div>
    </div>
  )
}
