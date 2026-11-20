import { useState } from 'react'
import { BackIcon } from '@kow/shared'
import { Link } from '../router'
import { useQueue } from '../api/hooks'
import { PageSection } from '../components/PageSection'
import { LiveLogPanel } from '../components/LiveLog'
import { ProgressBar } from '../components/ProgressBar'
import { RunningTaskList, WorkerSlots } from '../components/RunningTasks'
import type { LogTarget } from '../api/logStream'
import { PRIORITIES, PRIORITY_LABEL } from './jobsModel'
import { when } from './librariesModel'
import './pages.css'
import './JobPage.css'

/** What moss's scheduler is doing right now: its worker slots and other lanes, what waits at each priority, the tasks
    running, and a live log. Reached from the Jobs page only; it has no place in the navigation. */
export function Queue() {
  const queue = useQueue()
  const data = queue.data
  const [logTarget, setLogTarget] = useState<LogTarget>({ type: 'all' })
  const selectedTask = logTarget.type === 'task' ? logTarget.id : undefined

  const workers = data?.lanes.find((lane) => lane.name === 'workers')
  const otherLanes = data?.lanes.filter((lane) => lane.name !== 'workers') ?? []

  return (
    <div className="list-page job-page">
      <div className="title-row"><div className="title-stack">
        <Link className="crumb" to="/jobs"><BackIcon />Jobs</Link>
        <h1>Task queue</h1>
      </div></div>
      {queue.isPending && <p className="drawer-note" role="status">Loading the queue…</p>}
      {queue.isError && (
        <p className="drawer-note" role="alert">
          Couldn't refresh the queue. <button className="btn" type="button" onClick={() => void queue.refetch()}>Retry</button>
        </p>
      )}
      <div className="job-body">
        {data && (
          <>
          <PageSection title="Workers">
            {workers ? <WorkerSlots lane={workers} tasks={data.running_tasks} /> : <p className="drawer-note">kownip reported no worker slots.</p>}
          </PageSection>

          {otherLanes.length > 0 && (
            <PageSection title="Shared limits">
              <ul className="lane-list">
                {otherLanes.map((lane) => (
                  <li key={lane.name}>
                    <ProgressBar
                      done={lane.used}
                      total={lane.capacity}
                      label={`${lane.name} lane`}
                      text={<span>{lane.name}: {lane.used} of {lane.capacity} in use</span>}
                      running={false}
                    />
                    {lane.paused_until && <p className="drawer-note">Paused until {when(lane.paused_until, new Date())}.</p>}
                  </li>
                ))}
              </ul>
            </PageSection>
          )}

          <PageSection title="Waiting by priority">
            <div className="stats">
              {PRIORITIES.map((priority) => (
                <div key={priority}>
                  <span className="s-label">{PRIORITY_LABEL[priority]}</span>
                  <span className="s-value">{(data.pending[priority] ?? 0).toLocaleString('en-GB')}</span>
                </div>
              ))}
            </div>
          </PageSection>

          <PageSection title="Running now">
            {data.running_tasks.length === 0 ? (
              <p className="drawer-note">No tasks are running.</p>
            ) : (
              <RunningTaskList
                tasks={data.running_tasks}
                selectedId={selectedTask}
                onLog={(task) => setLogTarget({ type: 'task', id: task.id })}
                onJobLog={(task) => task.job_id && setLogTarget({ type: 'job-live', id: task.job_id })}
              />
            )}
          </PageSection>
          </>
        )}
        {logTarget.type !== 'all' && (
          <button className="btn live-open" type="button" onClick={() => setLogTarget({ type: 'all' })}>Show all task logs</button>
        )}
        <LiveLogPanel
          flat
          key={logTarget.type === 'all' ? 'all' : `${logTarget.type}:${logTarget.id}`}
          title="Live task log"
          target={logTarget}
        />
      </div>
    </div>
  )
}
