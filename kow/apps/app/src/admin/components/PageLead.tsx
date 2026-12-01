// A page's description. A wide screen shows the full text; a phone shows the one-sentence summary.
import type { ReactNode } from 'react'
import './PageLead.css'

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
  'requests.waiting': { description: 'Requests that wait for approval. kownip searches for a request when it is approved, and again later while nothing is found.', summary: 'Requests that wait for approval.' },
  'requests.all': { description: 'Every request and what happened to it.', summary: 'Every request and what happened to it.' },
  'requests.settings': { description: "Whether a request waits for an administrator, and the quality profile each library's requests use.", summary: 'How requests are approved, and the quality they get.' },
  'releases.profiles': { description: 'A profile says which qualities kownip accepts and when a better file replaces the one you have.', summary: 'Which qualities kownip accepts.' },
  'releases.formats': { description: 'A custom format tests a release name, its size and its other facts. A profile gives each format a score.', summary: 'Tests that score a release by its name and facts.' },
  'releases.sizes': { description: 'Size limits reject a release that is too small or too large for its quality.', summary: 'The smallest and largest size for each quality.' },
  settings: { description: 'A change applies at once and never interrupts a job that is already running.', summary: 'A change here applies at once.' },
  logs: { description: 'What kownip writes to its log, newest first, and the log files it keeps.', summary: 'What kownip writes to its log, newest first.' },
  dashboard: { description: 'The state of the server: what needs attention, the libraries and the jobs.', summary: 'The state of the server at a glance.' },
  library: { description: 'The libraries on this server: their folders, counts and scans.', summary: 'The libraries on this server.' },
  'library.settings': { description: 'How kownip reads, names and describes the files of every library.', summary: 'How kownip reads and names the library files.' },
  users: { description: 'The people who can sign in, and what each one can do.', summary: 'The people who can sign in.' },
  apps: { description: 'The apps that can sign in with kownip, and their keys.', summary: 'The apps that can sign in with kownip.' },
  'apps.keys': { description: 'An access key lets another app read the library as one user. The app sees the libraries that user may see.', summary: 'Keys that let other apps read the library.' },
  'apps.strm': { description: 'kownip writes a .strm file for each video into a folder. Another app adds that folder as a library and plays the files from kownip.', summary: 'A folder of link files that other apps play.' },
  'apps.webdav': { description: 'Players and file managers (Infuse, VLC, Kodi, Finder) can open the library as a read-only WebDAV share. It holds the libraries the key\'s user may see.', summary: 'The library as a WebDAV share.' },
  'apps.mount': { description: 'kownip mounts the library as a read-only folder on the computer that runs it. Plex, Jellyfin or a file manager can read the folder. Sonarr and Radarr cannot use it as a root folder, because they cannot write to it.', summary: 'The library as a read-only folder on the server.' },
  playback: { description: 'What the server does when a title plays: transcoding and streams.', summary: 'What the server does when a title plays.' },
  jobs: { description: 'The work the server does in the background, and what it did.', summary: 'The work the server does in the background.' },
  'jobs.settings': { description: 'How many background tasks run at once, and how long finished jobs and their logs are kept.', summary: 'How many tasks run at once and how long jobs are kept.' },
  issues: { description: 'Problems the server found, and what to do about them.', summary: 'Problems the server found.' },
} as const satisfies Record<string, { description: string; summary: string }>

export type PageLeadId = keyof typeof PAGE_LEADS

/** The page's lead line: the full description on a wide screen, the summary on a phone. `description` replaces the stored
    one where the page words it with live numbers; `before` goes in front of the full text. */
export function PageLead({ id, className, description, before }: { id: PageLeadId; className?: string; description?: ReactNode; before?: ReactNode }) {
  const lead = PAGE_LEADS[id]
  return (
    <p className={className ? `page-lead ${className}` : 'page-lead'}>
      <span className="page-lead-long">{before}{description ?? lead.description}</span>
      <span className="page-lead-short">{lead.summary}</span>
    </p>
  )
}

/** The lead of each page in the admin nav and each section page (`SECTION_PAGES`), by route. A route here with no entry
    in PAGE_LEADS would show a title with nothing under it on a phone; a test checks that every route has one. */
export const ROUTE_LEADS: Record<string, PageLeadId> = {
  '/dashboard': 'dashboard', '/library': 'library', '/library/settings': 'library.settings',
  '/requests': 'requests.waiting', '/requests/all': 'requests.all', '/requests/settings': 'requests.settings',
  '/releases': 'releases.search', '/releases/profiles': 'releases.profiles', '/releases/formats': 'releases.formats', '/releases/sizes': 'releases.sizes',
  '/download': 'download.queue', '/download/history': 'download.history', '/download/blocklist': 'download.blocklist', '/download/indexers': 'download.indexers', '/download/clients': 'download.clients',
  '/users': 'users', '/apps': 'apps', '/apps/keys': 'apps.keys', '/apps/strm': 'apps.strm', '/apps/webdav': 'apps.webdav', '/apps/mount': 'apps.mount', '/playback': 'playback', '/settings': 'settings', '/jobs': 'jobs', '/jobs/settings': 'jobs.settings', '/issues': 'issues', '/logs': 'logs', '/developer': 'developer',
}
