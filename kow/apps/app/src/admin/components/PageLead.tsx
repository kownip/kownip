// A page's description. A wide screen shows the full text; a phone shows the one-sentence summary.
import type { ReactNode } from 'react'
import { PageHeaderLead } from '@kow/shared'

/** Every admin page's (and view's) description and its phone summary. A summary is one short sentence that says what
    the page is for. A page with a description must have one here (a test checks it). */
export const PAGE_LEADS = {
  developer: { description: 'Tools for the person who runs this server.', summary: 'Tools for the server owner.' },
  'download.queue': { description: 'What the download clients are fetching now. kownip adds a download to the library when it is done.', summary: 'What the download clients are fetching now.' },
  'download.history': { description: 'Downloads that were imported, failed or removed.', summary: 'Finished downloads and what happened to them.' },
  'download.blocklist': { description: 'Releases that failed. kownip does not grab them again.', summary: 'Releases that kownip does not grab again.' },
  'download.indexers': { description: 'An indexer lists releases. kownip asks every enabled indexer when it searches.', summary: 'The sites that list releases.' },
  'download.clients': { description: 'A download client gets the release that kownip picks. kownip follows the download and adds the files to the library when it is done.', summary: 'The programs that download the releases.' },
  'releases.search': { description: 'Search the indexers yourself. Every release shows if it is accepted and why not. The rules are in Profiles, Formats and Sizes.', summary: 'Search the indexers for releases.' },
  requests: { description: 'The titles that users asked for. kownip searches for a request when it is approved, and again later while nothing is found.', summary: 'The titles that users asked for.' },
  'requests.settings': { description: "Whether a request waits for an administrator, and the quality profile each library's requests use.", summary: 'How requests are approved, and the quality they get.' },
  'releases.profiles': { description: 'A profile says which qualities kownip accepts and when a better file replaces the one you have.', summary: 'Which qualities kownip accepts.' },
  'releases.formats': { description: 'A custom format tests a release name, its size and its other facts. A profile gives each format a score.', summary: 'Tests that score a release by its name and facts.' },
  'releases.sizes': { description: 'Size limits reject a release that is too small or too large for its quality.', summary: 'The smallest and largest size for each quality.' },
  settings: { description: 'A change applies at once and never interrupts a job that is already running.', summary: 'A change here applies at once.' },
  logs: { description: 'What kownip writes to its log, newest first, and the log files it keeps.', summary: 'What kownip writes to its log, newest first.' },
  dashboard: { description: 'The state of the server: what needs attention, the libraries and the jobs.', summary: 'The state of the server at a glance.' },
  insights: { description: 'What people watched, when and on what, how the library grows, how much data the server sent, and what went wrong. Each figure covers the range and filters under the tabs.', summary: 'What people watched, and how the server delivered it.' },
  library: { description: 'The libraries on this server: their folders, counts and scans.', summary: 'The libraries on this server.' },
  'library.settings': { description: 'How kownip reads, names and describes the files of every library.', summary: 'How kownip reads and names the library files.' },
  'library.sharing': { description: 'Other apps can read the library three ways: a folder of .strm files, a WebDAV share or a folder on the server. Each one uses an access key and shows the libraries that key\'s user may see.', summary: 'How other apps read the library.' },
  users: { description: 'The people who can sign in, and what each one can do.', summary: 'The people who can sign in.' },
  apps: { description: 'The apps that can sign in with kownip, and their keys.', summary: 'The apps that can sign in with kownip.' },
  'apps.keys': { description: 'An access key lets another app read the library as one user. The app sees the libraries that user may see.', summary: 'Keys that let other apps read the library.' },
  playback: { description: 'What the server does when a title plays: transcoding and streams.', summary: 'What the server does when a title plays.' },
  jobs: { description: 'The work the server does in the background, and what it did.', summary: 'The work the server does in the background.' },
  'jobs.settings': { description: 'How many background tasks run at once, and how long finished jobs and their logs are kept.', summary: 'How many tasks run at once and how long jobs are kept.' },
  segments: { description: 'Where each episode and movie has its intro, recap and credits, so the player can skip them. Open a title to see what each source found and to fix a segment by hand.', summary: 'The intros, recaps and credits the player can skip.' },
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
