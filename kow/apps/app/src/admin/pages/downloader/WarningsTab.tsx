import { EmptyState, Pill } from '@kow/shared'
import type { DownloaderWarning, UsenetSnapshot } from '../../api/queries/downloader'
import { shortDate } from '../acquisition/queueModel'

/** What a warning is about: its server, and its download by name when the list still has it. */
function source(w: DownloaderWarning, jobs: UsenetSnapshot['jobs']): string {
  const job = w.job ? jobs.find((j) => j.id === w.job)?.name : undefined
  return [w.server, job].filter(Boolean).join(' · ')
}

/** What the downloaders warned about, newest first. */
export function WarningsTab({ usenet: u }: { usenet: UsenetSnapshot }) {
  if (u.warnings.length === 0) {
    return <EmptyState className="acq-empty dlr-empty" fill={false}>No warnings. When a server or a download has a problem, it shows here.</EmptyState>
  }
  return (
    <ul className="dlr-warns" aria-label="Warnings">
      {u.warnings.map((w, i) => (
        <li key={`${w.at}:${i}`} className="dlr-warn-row" data-level={w.level}>
          <Pill tone={w.level === 'error' ? 'negative' : 'warning'}>{w.level === 'error' ? 'Error' : 'Warning'}</Pill>
          <div className="dlr-warn-body">
            <p className="dlr-warn-text">{w.text}</p>
            {source(w, u.jobs) && <p className="dlr-warn-source">{source(w, u.jobs)}</p>}
          </div>
          <span className="dlr-warn-meta">
            {w.repeats > 1 && <span className="dlr-repeats" title={`The same warning came ${w.repeats} times within a minute.`}>×{w.repeats}</span>}
            <time dateTime={w.at}>{shortDate(w.at)}</time>
          </span>
        </li>
      ))}
    </ul>
  )
}
