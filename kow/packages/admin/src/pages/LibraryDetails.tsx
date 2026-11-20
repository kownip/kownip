import type { Job, LibraryCounts } from '../api/client'
import { isActiveState, useUpdateLibrary } from '../api/hooks'
import { PencilIcon, RefreshIcon, ScanIcon, Select, Switch, type MenuEntry } from '@kow/shared'
import { Dash } from './LibraryStatus'
import { INTERVAL_OPTIONS, KIND_LABEL, formatBytes, formatInterval, isScanResult, when, type LibraryRow } from './librariesModel'
import './LibraryDetails.css'

const num = (n: number) => n.toLocaleString('en-GB')
const NO_COUNTS = 'Counts are unavailable right now.'

export interface LibraryDetailsProps {
  row: LibraryRow
  counts: LibraryCounts | undefined
  jobs: Job[]
  now: Date
  onOpen: (id: string) => void
  onScan: (id: string) => void
  onRefreshMetadata: (id: string) => void
  onEdit: (id: string) => void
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

export function LibraryDetails({ row, counts, jobs, now, onOpen, onScan, onRefreshMetadata, onEdit }: LibraryDetailsProps) {
  const { lib } = row
  const update = useUpdateLibrary()
  const notes = statusNotes(row, counts, jobs)
  const stat = (label: string, value: number | undefined, text = value === undefined ? '' : num(value)) => (
    <div key={label} data-material="well">
      <span className="s-label">{label}</span>
      <span className="s-value">{value === undefined ? <Dash title={NO_COUNTS} /> : text}</span>
    </div>
  )
  const size = counts?.size_bytes === undefined ? '' : formatBytes(counts.size_bytes)
  const stats = lib.kind === 'movies'
    ? [
        stat('Movies', counts?.movies),
        stat('Files', counts?.files),
        stat('Size', counts?.size_bytes, size),
        stat('Unmatched', counts?.unmatched),
        stat('Not probed', counts?.unprobed),
      ]
    : [
        stat('Series', counts?.series),
        stat('Seasons', counts?.seasons),
        stat('Episodes', counts?.episodes),
        stat('Files', counts?.files),
        stat('Size', counts?.size_bytes, size),
        stat('Unmatched', counts?.unmatched),
        stat('Not probed', counts?.unprobed),
      ]
  const intervals: MenuEntry[] = INTERVAL_OPTIONS.map(([seconds, label]) => ({
    label,
    checked: seconds === lib.scan_interval_s,
    onSelect: () => {
      if (seconds !== lib.scan_interval_s) update.mutate({ id: lib.id, patch: { scan_interval_s: seconds } })
    },
  }))

  return (
    <div className="lib-details" role="group" aria-label={`${lib.name} details`}>
      <dl className="facts">
        <div><dt>Kind</dt><dd>{KIND_LABEL[lib.kind]}</dd></div>
        <div><dt>Root path</dt><dd className="mono">{lib.root_path}</dd></div>
        <div><dt>Storage</dt><dd>{lib.storage_type}</dd></div>
        <div><dt>Added</dt><dd>{when(lib.created_at, now)}</dd></div>
        <div><dt>Last scan</dt><dd>{lib.last_scan_at ? when(lib.last_scan_at, now) : 'Never'}</dd></div>
        <div><dt>Scan interval</dt><dd>{formatInterval(lib.scan_interval_s)}</dd></div>
      </dl>
      <div className="stats">{stats}</div>
      {notes.length > 0 && (
        <ul className="lib-status-notes" aria-label="Library status">
          {notes.map((note, index) => <li key={index}>{note}</li>)}
        </ul>
      )}
      <div className="lib-quick">
        <Select name="Scan interval" value={formatInterval(lib.scan_interval_s)} items={intervals} disabled={update.isPending} />
        <Switch
          label="Automatically look up metadata"
          checked={lib.auto_metadata}
          disabled={update.isPending}
          onChange={(checked) => update.mutate({ id: lib.id, patch: { auto_metadata: checked } })}
        />
      </div>
      <div className="lib-actions">
        <button type="button" className="btn" onClick={() => onScan(lib.id)}><ScanIcon />Scan library</button>
        <button type="button" className="btn" onClick={() => onRefreshMetadata(lib.id)}><RefreshIcon />Refresh metadata</button>
        <button type="button" className="btn" onClick={() => onOpen(lib.id)}>Open library</button>
        <button type="button" className="icon-btn" title={`Edit ${lib.name}`} aria-label={`Edit ${lib.name}`} onClick={() => onEdit(lib.id)}><PencilIcon /></button>
      </div>
    </div>
  )
}
