import { useParams } from 'react-router'
import { ApiError, BackIcon, ErrorPanel, Panel } from '@kow/shared'
import { JobReportActions } from '../components/JobReportActions'
import { Link } from '../router'
import { useRetryTask, useTask } from '../api/queries/jobs'
import { LiveLogPanel } from '../components/LiveLog'
import './pages.css'
import './JobPage.css'

export function TaskPage() {
  const { id } = useParams()
  const query = useTask(id)
  const retry = useRetryTask()
  const task = query.data
  const notFound = query.error instanceof ApiError && query.error.status === 404

  return (
    <div className="list-page job-page">
      <div className="kow-page-title"><div className="title-stack">
        <Link className="crumb" to={task?.job_id ? `/jobs/${task.job_id}` : '/jobs'}><BackIcon />{task?.job_id ? 'Job' : 'Jobs'}</Link>
        <h1>{task?.label ?? task?.key ?? 'Task'}</h1>
      </div></div>
      {query.isPending && <p role="status">Loading the task…</p>}
      {notFound && <p>Task not found. Completed tasks may no longer be stored.</p>}
      {query.isError && !notFound && <ErrorPanel error={query.error} title="Couldn't load the task" onRetry={() => void query.refetch()} />}
      {task && <>
        <Panel title="Details">
          <dl>
            <dt>Kind</dt><dd>{task.kind}</dd>
            <dt>Key</dt><dd>{task.key}</dd>
            <dt>State</dt><dd>{task.state}</dd>
            <dt>Priority</dt><dd>{task.priority}{task.aged ? ' (aged)' : ''}</dd>
            <dt>Attempts</dt><dd>{task.attempts} of {task.max_attempts}</dd>
            <dt>Created</dt><dd>{new Date(task.created_at).toLocaleString()}</dd>
            {task.retry_at && <><dt>Retry at</dt><dd>{new Date(task.retry_at).toLocaleString()}</dd></>}
            {task.last_error && <><dt>Last error</dt><dd>{task.last_error}</dd></>}
          </dl>
          {task.state === 'failed' && <button className="btn" type="button" disabled={retry.isPending} onClick={() => retry.mutate(task.id)}>Retry task</button>}
          {task.job_id && <JobReportActions jobId={task.job_id} />}
        </Panel>
        <LiveLogPanel key={task.id} title="Live task log" target={{ type: 'task', id: task.id }} />
      </>}
    </div>
  )
}
