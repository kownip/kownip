import { useRef, useState } from 'react'
import { BackIcon, Surface } from '@kow/shared'
import { Link } from '../router'
import { useSchedulerQueue } from '../api/queries/jobs'
import { LiveLogPanel } from '../components/LiveLog'
import { WorkerCapacity } from '../components/WorkerCapacity'
import { RunningTaskList, type RunningTask } from '../components/RunningTasks'
import type { LogTarget } from '../api/queries/logStream'
import { PRIORITIES, PRIORITY_LABEL } from './jobsModel'
import { when } from './librariesModel'
import './pages.css'
import './JobPage.css'
import './Queue.css'

const ALL_LOGS: { target: LogTarget; label: string; taskId?: string } = {
  target: { type: 'all' },
  label: 'All running tasks',
}
export function Queue() {
  const queue = useSchedulerQueue()
  const data = queue.data
  const [log, setLog] = useState(ALL_LOGS)
  const logPanel = useRef<HTMLDivElement>(null)
  const logType = log.target.type

  function openLog(task: RunningTask, type: 'task' | 'job-live') {
    const id = type === 'task' ? task.id : task.job_id
    if (!id) return
    const label = type === 'task' ? task.kind : `Job for ${task.kind}`
    setLog({ target: { type, id }, label: `${label} · ${task.key}`, taskId: task.id })
    if (window.matchMedia?.('(max-width: 860px)').matches) {
      logPanel.current?.scrollIntoView?.({ block: 'start' })
    }
  }

  const workers = data?.lanes.find((lane) => lane.name === 'workers')
  const available = workers ? Math.max(0, workers.capacity - workers.used) : 0
  const otherLanes = data?.lanes.filter((lane) => lane.name !== 'workers') ?? []
  const priorities = PRIORITIES.map((priority) => ({
    label: PRIORITY_LABEL[priority], count: data?.pending[priority] ?? 0,
  }))
  const waiting = priorities.reduce((sum, priority) => sum + priority.count, 0)

  return (
    <div className="list-page job-page task-queue-page">
      <div className="kow-page-title"><div className="title-stack">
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
            <div className="queue-overview">
              <Surface as="section" className="queue-panel" aria-label="Workers">
                <WorkerCapacity workers={workers} heading />
                <p className="drawer-note">{workers ? `${available.toLocaleString()} ${available === 1 ? 'slot' : 'slots'} available` : 'kownip reported no worker slots.'}</p>
                {workers?.paused_until && <p className="drawer-note">Paused until {when(workers.paused_until, new Date())}.</p>}
              </Surface>
              <Surface as="section" className="queue-panel" aria-label="Waiting by priority">
                <div className="queue-panel-heading">
                  <h2>Waiting by priority</h2>
                  <span><strong data-waiting={waiting ? '' : undefined}>{waiting.toLocaleString()}</strong> {waiting === 1 ? 'task' : 'tasks'}</span>
                </div>
                <ul className="queue-priorities">
                  {priorities.map(({ label, count }) => (
                    <li key={label}>
                      <div className="queue-priority-label"><span>{label}</span><span>{count.toLocaleString()}</span></div>
                      <div className="queue-track" aria-hidden="true">
                        <span style={{ inlineSize: `${waiting > 0 ? count / waiting * 100 : 0}%` }} />
                      </div>
                    </li>
                  ))}
                </ul>
              </Surface>
            </div>

            <div className="queue-activity" data-has-limits={otherLanes.length > 0 ? '' : undefined}>
              <Surface as="section" className="queue-panel queue-running" aria-label="Running now">
                <div className="queue-panel-heading">
                  <h2>Running now</h2>
                  <span>{data.running.toLocaleString()} {data.running === 1 ? 'task' : 'tasks'}</span>
                </div>
                {data.running_tasks.length === 0 ? (
                  <p className="drawer-note">No tasks are running.</p>
                ) : (
                  <RunningTaskList
                    tasks={data.running_tasks}
                    selectedId={logType === 'task' ? log.taskId : undefined}
                    selectedJobTaskId={logType === 'job-live' ? log.taskId : undefined}
                    onLog={(task) => openLog(task, 'task')}
                    onJobLog={(task) => openLog(task, 'job-live')}
                  />
                )}
              </Surface>

              {otherLanes.length > 0 && (
                <Surface as="section" className="queue-panel queue-limits" aria-label="Shared limits">
                  <h2>Shared limits</h2>
                  <ul className="queue-lanes">
                    {otherLanes.map((lane) => {
                      const full = lane.capacity > 0 && lane.used >= lane.capacity
                      const fill = lane.capacity > 0 ? Math.min(100, lane.used / lane.capacity * 100) : 0
                      return (
                        <li key={lane.name} data-full={full ? '' : undefined}>
                          <div className="queue-lane-label">
                            <strong>{lane.name === 'cpu' || lane.name === 'tmdb' ? lane.name.toUpperCase() : lane.name}</strong>
                            <span>{lane.used.toLocaleString()} / {lane.capacity.toLocaleString()}{full && <span className="queue-limit-note"> · At limit</span>}</span>
                          </div>
                          <div className="queue-track" aria-hidden="true"><span style={{ inlineSize: `${fill}%` }} /></div>
                          {lane.paused_until && <p className="drawer-note">Paused until {when(lane.paused_until, new Date())}.</p>}
                        </li>
                      )
                    })}
                  </ul>
                </Surface>
              )}
            </div>
          </>
        )}
        <div className="queue-log" ref={logPanel}>
          <Surface className="queue-panel">
            <LiveLogPanel
              flat
              key={log.target.type === 'all' ? 'all' : `${log.target.type}:${log.target.id}`}
              title="Live task log"
              target={log.target}
              scope={{ label: log.label, onShowAll: logType !== 'all' ? () => setLog(ALL_LOGS) : undefined }}
            />
          </Surface>
        </div>
      </div>
    </div>
  )
}
