/* The Scheduled page (`/jobs/scheduled`), a page of Jobs: the timers kownip runs by itself. Where moss names the setting
   that holds a schedule (or the schedule is a library's own), the interval is a button that changes it. */
import { useState } from 'react'
import { ErrorPanel, PageHeader, Surface, describeError, useNow } from '@kow/shared'
import { Link } from '../router'
import { useRunSchedule, useSchedules, type Schedule, type ScheduleRun } from '../api/queries/jobs'
import { JOBS_PATH, JOBS_SETTINGS } from '../components/navItems'
import { pageLead } from '../components/PageLead'
import { SectionGear, SectionNav } from '../components/SectionNav'
import { SettingsToggle } from '../components/SettingsToggle'
import { RssIntervalModal } from './RssIntervalModal'
import { isChangeable, ScheduleEditModal } from './ScheduledJobsEdit'
import { RSS_INTERVAL } from './settingsModel'
import { howOften, lastRunText, nextRunText, runSummary } from './scheduledModel'
import './pages.css'
import './ScheduledJobs.css'

type Outcome = { run: ScheduleRun } | { error: string }

function ScheduleRow({ schedule, now }: { schedule: Schedule; now: Date }) {
  const run = useRunSchedule()
  const [outcome, setOutcome] = useState<Outcome>()
  const [editing, setEditing] = useState(false)
  const often = howOften(schedule)
  const start = () => {
    setOutcome(undefined)
    run.mutate(schedule.id, {
      onSuccess: (answer) => setOutcome({ run: answer }),
      // moss's own text: not_runnable and export_off say what to change.
      onError: (error) => setOutcome({ error: describeError(error, '').message }),
    })
  }
  return (
    <li className="sj-row">
      <div className="sj-what">
        <span className="sj-name">{schedule.label}</span>
        {isChangeable(schedule) ? (
          <button type="button" className="sj-often sj-change" aria-label={`${often}. Change the schedule of ${schedule.label}`} onClick={() => setEditing(true)}>{often}</button>
        ) : (
          <span className="sj-often">{often}</span>
        )}
      </div>
      <dl className="sj-times">
        <div><dt>Last run</dt><dd>{lastRunText(schedule, now)}</dd></div>
        <div><dt>Next run</dt><dd>{nextRunText(schedule, now)}</dd></div>
      </dl>
      {schedule.runs_as_task && (
        <button type="button" className="btn sj-run" aria-label={`Run now: ${schedule.label}`} disabled={run.isPending} onClick={start}>
          {run.isPending ? 'Starting…' : 'Run now'}
        </button>
      )}
      {outcome && (
        'error' in outcome ? (
          <p className="sj-result sj-error" role="alert">{outcome.error}</p>
        ) : (
          <p className="sj-result" role="status">
            {runSummary(outcome.run)}
            {outcome.run.jobs.map((job, index) => (
              <Link key={job.job_id} to={`/jobs/${job.job_id}`}>{outcome.run.jobs.length === 1 ? 'Open job' : `Open job ${index + 1}`}</Link>
            ))}
          </p>
        )
      )}
      {editing && (schedule.setting === RSS_INTERVAL ? (
        <RssIntervalModal label={schedule.label} onClose={() => setEditing(false)} />
      ) : (
        <ScheduleEditModal
          schedule={schedule}
          onClose={() => setEditing(false)}
          onRefused={(error) => setOutcome({ error })}
        />
      ))}
    </li>
  )
}

/** The Scheduled page: the Jobs title, its lead, then the timers. */
export function ScheduledJobs() {
  const now = useNow(1000)
  return (
    <div className="list-page page-head">
      <PageHeader
        title="Jobs"
        {...pageLead('jobs.scheduled')}
        actions={<SettingsToggle open={false} page={JOBS_PATH} settings={JOBS_SETTINGS} title="Jobs settings" />}
        phoneActions={<SectionGear page={JOBS_PATH} />}
      />
      <SectionNav page={JOBS_PATH} />
      <ScheduleList now={now} />
    </div>
  )
}

/** The timers kownip runs by itself, with when each ran and runs next, and "Run now" for the ones that make a job. */
function ScheduleList({ now }: { now: Date }) {
  const schedulesQ = useSchedules()
  const items = schedulesQ.data?.items
  return (
    <section className="scheduled-jobs" aria-label="Scheduled">
      {schedulesQ.isError && !items ? (
        <ErrorPanel error={schedulesQ.error} title="Couldn't load the schedules" onRetry={() => void schedulesQ.refetch()} />
      ) : !items ? (
        <p className="sj-none">Loading the schedules…</p>
      ) : items.length === 0 ? (
        <p className="sj-none">Nothing is scheduled.</p>
      ) : (
        <Surface variant="panel" className="sj-panel">
          <ul>
            {items.map((schedule) => <ScheduleRow key={schedule.id} schedule={schedule} now={now} />)}
          </ul>
        </Surface>
      )}
    </section>
  )
}
