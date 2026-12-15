import { Fragment, useState } from 'react'
import type { Job, LibraryCounts } from '../api/queries/jobs'
import { useUpdateLibrary } from '../api/queries/libraries'
import { ChevronIcon, Drawer, isActiveState, LibraryIcon, PencilIcon, RefreshIcon, ScanIcon, Switch, Chips, tabPanelId } from '@kow/shared'
import { Dash, StatusPill } from './LibraryStatus'
import { KIND_WORD } from './jobsModel'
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
}

const JOB_NOTE_LABEL: Partial<Record<Job['kind'], string>> = {
  scan: 'Scan',
  metadata: 'Metadata refresh',
  segments: 'Intro and credits detection',
  'segments.community': 'Community segments',
}

function statusNotes(row: LibraryRow, counts: LibraryCounts | undefined, jobs: Job[]) {
  const notes: string[] = []
  for (const job of jobs) {
    if (job.key !== row.lib.id || job.kind === 'reindex' || !isActiveState(job.state)) continue
    const label = JOB_NOTE_LABEL[job.kind] ?? KIND_WORD[job.kind]
    notes.push(`${label} is ${job.state}.`)
  }

  const result = row.scan?.result
  const failed = isScanResult(result) ? result.failed_total : 0
  const skipped = isScanResult(result) ? result.skipped_total : 0
  if (!row.lib.last_scan_at) notes.push('This library has never been scanned.')
  if (failed) notes.push(`The last scan failed to process ${num(failed)} ${failed === 1 ? 'file' : 'files'}.`)
  if (skipped) {
    const first = isScanResult(result) ? result.skipped[0] : undefined
    const what = row.lib.kind === 'shows' ? 'not named like episodes' : 'not added'
    notes.push(
      `The last scan left out ${num(skipped)} video ${skipped === 1 ? 'file' : 'files'} (${what})${first ? `, such as ${first.path}` : ''}. ${first?.message ?? ''}`.trim(),
    )
  }
  if (!counts) notes.push(NO_COUNTS)
  if (counts?.unmatched) notes.push(`${num(counts.unmatched)} ${counts.unmatched === 1 ? 'item has' : 'items have'} no metadata match.`)
  if (counts?.unprobed) notes.push(`${num(counts.unprobed)} ${counts.unprobed === 1 ? 'file needs' : 'files need'} probing.`)
  return notes
}

/** What both layouts show: the counts, the status notes, the schedule and the metadata switch. */
function useDetailParts({ row, counts, jobs }: Pick<LibraryDetailsProps, 'row' | 'counts' | 'jobs'>) {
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
  return { notes, metric, check, size, metrics, schedule, metadataSwitch }
}

export function LibraryDetails({ row, counts, jobs, now, onOpen, onScan, onRefreshMetadata, onEdit }: LibraryDetailsProps) {
  const { lib } = row
  const { notes, check, metrics, schedule, metadataSwitch } = useDetailParts({ row, counts, jobs })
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

const SHEET_TABS = [
  { id: 'overview', label: 'Overview' },
  { id: 'schedule', label: 'Schedule' },
  { id: 'details', label: 'Details' },
] as const
type SheetTab = (typeof SHEET_TABS)[number]['id']

/** The phone's bottom sheet: the kind and status, then Overview, Schedule and Details chips. Scan and Refresh are
    pinned at the bottom; Edit sits in the header and Open closes the Overview. */
export function LibrarySheet({ onClose, ...props }: LibraryDetailsProps & { onClose: () => void }) {
  const { row, counts, jobs, now, onOpen, onScan, onRefreshMetadata, onEdit } = props
  const { lib } = row
  const { notes, check, metrics, size, schedule, metadataSwitch } = useDetailParts({ row, counts, jobs })
  const [tab, setTab] = useState<SheetTab>('overview')
  const panel = (id: SheetTab) => `${lib.id}-${id}`
  const chips = lib.kind === 'movies'
    ? [check('unmatched', counts?.unmatched), check('not probed', counts?.unprobed)]
    : [check('files', counts?.files), check('on disk', counts?.size_bytes, size), check('unmatched', counts?.unmatched), check('not probed', counts?.unprobed)]
  const lastScan = lib.last_scan_at ? when(lib.last_scan_at, now) : 'Never'
  return (
    <Drawer
      variant="bottom"
      title={lib.name}
      onClose={onClose}
      className="library-sheet"
      actions={<button type="button" className="icon-btn" aria-label="Edit library" onClick={() => onEdit(lib.id)}><PencilIcon /></button>}
      footer={
        <div className="lib-sheet-bar">
          <button type="button" className="btn primary" onClick={() => onScan(lib.id)}><ScanIcon />Scan library</button>
          <button type="button" className="btn" onClick={() => onRefreshMetadata(lib.id)}><RefreshIcon />Refresh metadata</button>
        </div>
      }
    >
      <div className="lib-details lib-sheet-body" role="group" aria-label={`${lib.name} details`}>
        <p className="lib-sheet-id">{KIND_LABEL[lib.kind]}<StatusPill kind={row.kind} job={row.running} /></p>
        <div className="lib-sheet-tabs">
          <Chips label={`${lib.name} details`} tabs={SHEET_TABS.map((t) => ({ id: panel(t.id), label: t.label }))}
            value={panel(tab)} onChange={(id) => setTab(id.slice(lib.id.length + 1) as SheetTab)} />
        </div>
        <div role="tabpanel" id={tabPanelId(panel(tab))} aria-labelledby={`tab-${panel(tab)}`} className="lib-sheet-panel" key={tab}>
          {tab === 'overview' && <>
            <section className="lib-section" aria-label="In this library">
              <dl className="lib-metrics">{metrics.slice(0, 3)}</dl>
              <p className="lib-checks">{chips}</p>
            </section>
            {notes.length > 0 && (
              <ul className="lib-status-notes" aria-label="Library status">
                {notes.map((note, index) => <li key={index}>{note}</li>)}
              </ul>
            )}
            <ul className="lib-group" data-material="well">
              <li>
                <button type="button" className="lib-row-btn" onClick={() => onOpen(lib.id)}>
                  <LibraryIcon /><span><b>Open library</b><small>Browse titles</small></span><ChevronIcon className="lib-row-chev" />
                </button>
              </li>
            </ul>
          </>}
          {tab === 'schedule' && <>
            <ul className="lib-group" data-material="well">
              <li>{schedule}</li>
              <li>{metadataSwitch}</li>
            </ul>
            <dl className="lib-group" data-material="well">
              <div><dt>Last scan</dt><dd>{lastScan}</dd></div>
            </dl>
          </>}
          {tab === 'details' && (
            <dl className="lib-group" data-material="well">
              <div><dt>Storage</dt><dd>{lib.storage_type}</dd></div>
              <div><dt>Added</dt><dd>{when(lib.created_at, now)}</dd></div>
              <div><dt>Last scan</dt><dd>{lastScan}</dd></div>
              <div className="stack"><dt>Folder</dt><dd className="mono">{breakable(lib.root_path)}</dd></div>
            </dl>
          )}
        </div>
      </div>
    </Drawer>
  )
}
