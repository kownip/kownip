// A page's description. A wide screen shows the full text; a phone shows the one-sentence summary.
import type { ReactNode } from 'react'
import { PageHeaderLead } from '@kow/shared'

/** Every admin page's (and view's) description and its phone summary. A description is at most two lines on a wide
    screen (MAX_LEAD characters; a test checks it), so every page's head has the same size. A summary is one short sentence that says what
    the page is for. A page with a description must have one here (a test checks it). */
/** The longest description: two lines of the page lead (`.kow-page-lead`, 62ch wide). */
export const MAX_LEAD = 130

export const PAGE_LEADS = {
  'download.queue': { description: 'What the download clients are fetching now. kownip adds a download to the library when it is done.', summary: 'What the download clients are fetching now.' },
  'download.history': { description: 'Downloads that were imported, failed or removed.', summary: 'Finished downloads and what happened to them.' },
  'download.blocklist': { description: 'Releases that failed. kownip does not grab them again.', summary: 'Releases that kownip does not grab again.' },
  'download.indexers': { description: 'An indexer lists releases. kownip asks every enabled indexer when it searches.', summary: 'The sites that list releases.' },
  'download.clients': { description: "kownip sends each release it picks to a download client: one of its own downloaders or another program.", summary: 'The downloaders and programs that get the releases.' },
  'download.settings': { description: 'Which releases kownip downloads by itself, and how long it waits for a better one first.', summary: 'What kownip downloads by itself, and when.' },
  requests: { description: 'The titles that users asked for. kownip searches for a request when it is approved, and again later while nothing is found.', summary: 'The titles that users asked for.' },
  'requests.settings': { description: 'How requests are approved, and what a request uses when it names nothing.', summary: 'How requests are approved.' },
  'requests.profiles': { description: 'A profile says which qualities kownip accepts and when a better file replaces the one you have.', summary: 'Which qualities kownip accepts and upgrades to.' },
  'requests.formats': { description: 'A custom format tests a release name, its size and its other facts. A profile gives each format a score.', summary: 'Tests on a release. A profile scores each one.' },
  'requests.quality': { description: 'The name and the size limits of each quality. kownip refuses a release that is too small or too large.', summary: 'The name and the size limits of each quality.' },
  settings: { description: 'A change applies at once and never interrupts a job that is already running.', summary: 'A change here applies at once.' },
  logs: { description: 'What kownip writes to its log, newest first, and the log files it keeps.', summary: 'What kownip writes to its log, newest first.' },
  dashboard: { description: 'Live sessions, library health and server activity in one view.', summary: 'Sessions, library health and server activity.' },
  insights: { description: 'What people watched, and how the server delivered it.', summary: 'What people watched, and how the server delivered it.' },
  history: { description: 'Every playback session in the range, newest first.', summary: 'Every playback session, newest first.' },
  library: { description: 'The libraries on this server: their folders, counts and scans.', summary: 'The libraries on this server.' },
  'library.settings': { description: 'How kownip reads, names and describes the files of every library.', summary: 'How kownip reads and names the library files.' },
  'library.sharing': { description: 'Other apps read the library through .strm files, WebDAV, a server folder or the Jellyfin API. Each sees only its user\'s libraries.', summary: 'How other apps read the library.' },
  users: { description: 'The people who can sign in, and what each one can do.', summary: 'The people who can sign in.' },
  security: { description: 'How people sign in to kownip, and to other apps with their kownip account. A change applies at once.', summary: 'How people sign in to kownip.' },
  'security.apps': { description: 'The apps that people sign in to with their kownip account, and the key that signs their tokens.', summary: 'The apps that can sign in with kownip.' },
  'security.keys': { description: 'An access key lets another app read the library as one user. The app sees the libraries that user may see.', summary: 'Keys that let other apps read the library.' },
  network: { description: 'How people and other devices reach this server: its address, HTTPS and the proxies in front of it.', summary: 'How people reach this server.' },
  playback: { description: 'What the server does when a title plays: transcoding and streams.', summary: 'What the server does when a title plays.' },
  jobs: { description: 'The work the server does in the background, and what it did.', summary: 'The work the server does in the background.' },
  'jobs.scheduled': { description: 'The work kownip starts by itself on a timer: when each one ran, and when it runs next.', summary: 'The work kownip starts on a timer.' },
  'jobs.settings': { description: 'How many background tasks run at once, and how long finished jobs and their logs are kept.', summary: 'How many tasks run at once and how long jobs are kept.' },
  issues: { description: 'Problems the server found, and what to do about them.', summary: 'Problems the server found.' },
} as const satisfies Record<string, { description: string; summary: string }>

export type PageLeadId = keyof typeof PAGE_LEADS

/** A page's lead and summary, in the shape PageHeader takes: `<PageHeader title="Logs" {...pageLead('logs')} />`. */
export const pageLead = (id: PageLeadId) => ({ lead: PAGE_LEADS[id].description, summary: PAGE_LEADS[id].summary })

/** The lead line alone, for a page that draws its own title row. `description` replaces the stored one where the page
    words it with live numbers. */
export function PageLead({ id, description }: { id: PageLeadId; description?: ReactNode }) {
  return <PageHeaderLead lead={description ?? PAGE_LEADS[id].description} summary={PAGE_LEADS[id].summary} />
}
