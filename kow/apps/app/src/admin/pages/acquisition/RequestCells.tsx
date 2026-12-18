/* The cells of a request in the admin tables: the stage pill, the title (a link to its page
   when a library holds it) and the links to the request's job and downloads. */
import { Pill } from '@kow/shared'
import type { TitleRequest } from '../../api/queries/requests'
import { requestDownloadsPath } from '../../components/navItems'
import { AppLink, Link } from '../../router'
import { requestLabel, requestTitle, requestTone } from './requestModel'

/** The request's stage as a pill: Waiting for approval, Searching, Not found yet, Downloading, Added, Declined or
    Cancelled. */
export function RequestStatePill({ r }: { r: TitleRequest }) {
  return <Pill tone={requestTone(r)}>{requestLabel(r)}</Pill>
}

/** The title: `text`, by default its name and year. When a library holds the film or series (`title_id`), it links to
    the title's page in the app; else it is text. */
export function RequestTitleLink({ r, className, text }: { r: TitleRequest; className?: string; text?: string }) {
  const name = text ?? (r.title ? `${r.title}${r.year ? ` (${r.year})` : ''}` : r.metadata_id)
  if (!r.title_id) return <span className={className}>{name}</span>
  return <AppLink className={className} to={`/title/${encodeURIComponent(r.title_id)}`}>{name}</AppLink>
}

/** View job (the search that ran last, or runs now) and View downloads (when the request has one). */
export function RequestLinks({ r }: { r: TitleRequest }) {
  return (
    <>
      {r.job_id && <Link className="btn text" to={`/jobs/${encodeURIComponent(r.job_id)}`} aria-label={`View job for ${requestTitle(r)}`}>View job</Link>}
      {r.grab_id && <Link className="btn text" to={requestDownloadsPath(r.id)} aria-label={`View downloads for ${requestTitle(r)}`}>View downloads</Link>}
    </>
  )
}
