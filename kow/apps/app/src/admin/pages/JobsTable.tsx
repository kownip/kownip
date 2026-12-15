/* The jobs table: one flat table, newest first. Columns and the settings menu read one list. */
import type { ReactNode } from 'react'
import { DataTable, type DataTableColumn } from '../components/DataTable'
import { DotsIcon, Menu, type MenuEntry } from '@kow/shared'
import type { TablePrefsController } from '../components/tablePrefs'
import { Dash, JobDot } from './LibraryStatus'
import { duration, when } from './librariesModel'
import type { Job } from '../api/queries/jobs'
import { Progress } from '../components/JobProgress'
import {
  KIND_WORD,
  elapsedSeconds,
  formatElapsed,
  jobStart,
  jobStateRank,
  canRerun,
  jobTarget,
  jobTitle,
  KIND_SHORT,
  hadNothingToDo,
  resultSummary,
  type JobRow,
  type JobSortKey,
} from './jobsModel'

export type JobColumnId = JobSortKey | 'result' | 'act'
type JobColumn = DataTableColumn<JobRow, JobColumnId>
type JobColumnInfo = Omit<JobColumn, 'render' | 'sortValue'>

export const JOB_COLUMNS: readonly JobColumnInfo[] = [
  {
    id: 'state',
    header: 'State',
    defaultWidth: 40,
    minWidth: 40,
    hideable: false,
    resizable: false,
    headerHidden: true,
    label: false,
    cellClassName: 'state',
  },
  { id: 'job', header: 'Job', hideable: false, label: false, cellClassName: 'name', minWidth: 200 },
  { id: 'result', header: 'Result', defaultWidth: 300, minWidth: 160, cellClassName: 'dim result' },
  {
    id: 'started',
    header: 'When',
    numeric: true,
    defaultWidth: 120,
    cellClassName: 'last when',
    cellTitle: (row) => jobStart(row.job),
  },
  {
    id: 'act',
    header: 'Actions',
    defaultWidth: 44,
    hideable: false,
    resizable: false,
    headerHidden: true,
    label: false,
    cellClassName: 'act',
    pinned: 'right',
  },
]

export interface JobTableActions {
  onOpen: (id: string) => void
  onCancel: (jobId: string) => void
  onRerun: (job: Job) => void
}

/** What a row's menu offers when its row is one of several selected. */
export interface JobBulkActions {
  onCancel: () => void
}

interface ColumnContext {
  now: Date
  actions: JobTableActions
  selectedIds: ReadonlySet<string>
  /** How many of the selected jobs are still running. */
  runningSelected: number
  bulk: JobBulkActions
}

const CELLS: Record<JobColumnId, (ctx: ColumnContext) => Pick<JobColumn, 'render' | 'sortValue'>> = {
  state: () => ({
    sortValue: (row) => jobStateRank(row.job.state),
    render: (row) => <JobDot state={row.job.state} />,
  }),
  job: () => ({
    sortValue: (row) => jobTitle(row).toLowerCase(),
    render: (row) => (
      <>
        <span className="nm">{jobTarget(row.job, row.library)}</span>
        <span className="job-sub">
          <span className="kind-chip" title={KIND_WORD[row.job.kind]}>{KIND_SHORT[row.job.kind]}</span>
          {row.library && (
            <span className="job-path mono" title={row.library.root_path}><bdi>{row.library.root_path}</bdi></span>
          )}
        </span>
      </>
    ),
  }),
  result: () => ({
    render: (row) => {
      const { job } = row
      if (job.state === 'running') return <Progress job={job} library={jobTarget(job, row.library)} />
      if (job.state === 'failed' && job.error) return <span className="job-error result-text" title={job.error}>{job.error}</span>
      const text = resultSummary(job)
      if (text) return <span className="result-text" title={text}>{text}</span>
      return hadNothingToDo(job) ? <span className="result-text nothing">Nothing to do</span> : <Dash />
    },
  }),
  started: ({ now }) => ({
    sortValue: (row) => jobStart(row.job),
    render: (row) => (
      <>
        <span className="when-main">{when(jobStart(row.job), now)}</span>
        <span className="when-sub">
          {row.job.finished_at
            ? duration(jobStart(row.job), row.job.finished_at)
            : formatElapsed(elapsedSeconds(row.job, now))}
        </span>
      </>
    ),
  }),
  act: ({ actions, selectedIds, runningSelected, bulk }) => ({
    render: (row) => {
      const { job } = row
      const many = selectedIds.size > 1 && selectedIds.has(job.id)
      const items: MenuEntry[] = many
        ? [
            { group: `${selectedIds.size} jobs selected` },
            runningSelected > 0
              ? { label: `Cancel ${runningSelected} running ${runningSelected === 1 ? 'job' : 'jobs'}`, onSelect: bulk.onCancel }
              : { label: 'None of these are running', onSelect: () => {} },
          ]
        : [
            { label: 'Open job', onSelect: () => actions.onOpen(job.id) },
            ...(canRerun(row) ? [{ label: 'Re-run job', onSelect: () => actions.onRerun(job) }] : []),
            ...(job.state === 'running' ? [{ label: 'Cancel job', onSelect: () => actions.onCancel(job.id) }] : []),
          ]
      return (
        <Menu
          label={many ? `Actions for ${selectedIds.size} selected jobs` : `Actions for ${jobTitle(row)}`}
          triggerClassName="icon-btn row-menu"
          triggerLabel={`Actions for ${jobTitle(row)}`}
          items={items}
        >
          <DotsIcon />
        </Menu>
      )
    },
  }),
}

export function jobColumns(context: ColumnContext): JobColumn[] {
  return JOB_COLUMNS.map((info) => ({ ...info, ...CELLS[info.id](context) }))
}

interface JobsTableProps extends ColumnContext {
  rows: JobRow[]
  prefs: TablePrefsController
  loading?: boolean
  onRowSelect: (id: string, modifiers: { shift: boolean; meta: boolean; ctrl: boolean }) => void
  onRowLongPress: (id: string) => void
  /** Select mode is on, even with nothing selected: a tap toggles a row instead of opening it. */
  selecting: boolean
  onOrderChange: (ids: string[]) => void
  /** Rows per page; leave out to show every row. The page owns which page shows, so its toolbar can turn it. */
  pageSize?: number
  pagerExtra?: ReactNode
  page: number
  onPageChange: (page: number) => void
  onPagesChange: (pages: number) => void
}

export function JobsTable({ rows, prefs, loading = false, onRowSelect, onRowLongPress, selecting, onOrderChange, pageSize, pagerExtra, page, onPageChange, onPagesChange, ...context }: JobsTableProps) {
  return (
    <DataTable
      className="live-table dt-flat jobs-table"
      label="Jobs"
      rows={rows}
      columns={jobColumns(context)}
      rowKey={(row) => row.job.id}
      initialSort={{ id: 'started', dir: 'desc' }}
      prefs={prefs}
      selectedIds={context.selectedIds}
      onRowSelect={onRowSelect}
      onRowLongPress={onRowLongPress}
      selecting={selecting}
      plainClickOpens
      onOrderChange={onOrderChange}
      onRowOpen={context.actions.onOpen}
      loading={loading}
      pageSize={pageSize}
      pagerExtra={pagerExtra}
      page={page}
      onPageChange={onPageChange}
      onPagesChange={onPagesChange}
    />
  )
}
