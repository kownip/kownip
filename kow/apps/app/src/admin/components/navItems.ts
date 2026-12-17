import type { ComponentType } from 'react'
import {
  AppsIcon, JobsIcon, KeyIcon,
  BlocklistIcon, DownloadIcon, DriveIcon, HistoryIcon, LibrariesIcon, RequestsIcon, SettingsIcon, LayersIcon, RadarIcon, RosetteIcon, RulerIcon, SearchIcon, ServerIcon, type IconProps,
} from '@kow/shared'

export { JOBS_PATH, navGroups, NAV_GROUP_LABELS, type NavItem } from '../../systemNav'
import { JOBS_PATH } from '../../systemNav'

export const JOBS_SETTINGS = '/jobs/settings'
/** The Playback page (the play history), and the settings view its Settings button opens. */
export const PLAYBACK_PATH = '/playback'
export const PLAYBACK_SETTINGS = '/playback/settings'

/** The four destinations in the tab bar above 760px (the 761 to 860px rail); everything else is reached from the More
    screen. */
export const DEFAULT_PRIMARY: string[] = ['/dashboard', '/library', '/requests', '/download']
/** The same four on a server without acquisition. */
export const LIBRARY_PRIMARY: string[] = ['/dashboard', '/library', '/users', '/settings']

/** The admin destinations in the tab bar at 760px and below: Dashboard only, then More. Everything else is reached from
    the More screen; the phone top bar's mark goes back to the app. */
export const PHONE_PRIMARY: string[] = ['/dashboard']

export const MORE_PATH = '/more'

/** The Library page, and the settings view its gear opens. */
export const LIBRARY_PATH = '/library'
export const LIBRARY_SETTINGS = '/library/settings'
/** The Segments tab of the Library settings view (skip intro, recap and credits). The pages of a series, a title and a
    file are routes under it. */
export const SEGMENTS_PATH = `${LIBRARY_SETTINGS}/segments`

/** The pages that keep their settings behind a Settings button, as Library does. Releases and Download have pages of
    their own instead; they get a settings view when they have settings. */
export const REQUESTS_PATH = '/requests'
export const REQUESTS_SETTINGS = '/requests/settings'
export const RELEASES_PATH = '/releases'
export const DOWNLOAD_PATH = '/download'
/** The Download page with one grab highlighted, among the other downloads of its request when a request made it. */
export const grabDownloadsPath = (grabId: string) => `${DOWNLOAD_PATH}?grab=${encodeURIComponent(grabId)}`
/** The Download page with every download of one request. */
export const requestDownloadsPath = (requestId: string) => `${DOWNLOAD_PATH}?request=${encodeURIComponent(requestId)}`

/** A tab of a page's settings view, or one of a page's other pages: a route under the page, with its icon in the side
    rail. */
export interface SettingsTab { id: string; label: string; icon?: ComponentType<IconProps>; /** Listed only while a built-in download client is on (`whenBuiltin`). */ builtin?: true }

/** The Releases page's other pages (`/releases/<id>`): the rules that pick a release. The page itself is the search. */
export const RELEASE_VIEWS: SettingsTab[] = [
  { id: 'profiles', label: 'Profiles', icon: LayersIcon },
  { id: 'formats', label: 'Formats', icon: RosetteIcon },
  { id: 'sizes', label: 'Sizes', icon: RulerIcon },
]

/** The Download page's other pages (`/download/<id>`), in side rail order, under one tab strip. The page itself is
    the queue. */
export const DOWNLOAD_VIEWS: SettingsTab[] = [
  { id: 'history', label: 'History', icon: HistoryIcon },
  { id: 'blocklist', label: 'Blocklist', icon: BlocklistIcon },
  { id: 'indexers', label: 'Indexers', icon: RadarIcon },
  { id: 'clients', label: 'Clients', icon: ServerIcon },
  { id: 'downloader', label: 'Downloader', icon: DriveIcon, builtin: true },
]
export const DOWNLOADER_PATH = `${DOWNLOAD_PATH}/downloader`

/** The pages to list: those that need a built-in client only while one is on. */
export const whenBuiltin = <T extends { builtin?: true }>(pages: T[], builtinOn: boolean): T[] => pages.filter((page) => !page.builtin || builtinOn)

/** The Apps page: the apps that sign in with kownip. Its other page (`/apps/keys`) holds the access keys that let other
    apps read the library. */
export const APPS_PATH = '/apps'
export const APPS_VIEWS: SettingsTab[] = [
  { id: 'keys', label: 'Access keys', icon: KeyIcon },
]
export const ACCESS_KEYS_PATH = `${APPS_PATH}/keys`

/** A page of a section, for the phone: its name, icon and route. `settings` marks the section's settings view, which a
    phone opens from a gear on the title row instead of listing it with the others. */
export interface SubPage { label: string; icon: ComponentType<IconProps>; to: string; settings?: boolean; builtin?: true }

/** The sections that have pages of their own, by section path. A phone lists the pages without `settings` in a selector
    under the title, and puts the `settings` one behind the gear (SectionNav.tsx). */
export const SECTION_PAGES: Record<string, SubPage[]> = {
  [JOBS_PATH]: [{ label: 'Jobs', icon: JobsIcon, to: JOBS_PATH }, { label: 'Jobs settings', icon: SettingsIcon, to: JOBS_SETTINGS, settings: true }],
  [PLAYBACK_PATH]: [{ label: 'Play history', icon: HistoryIcon, to: PLAYBACK_PATH }, { label: 'Playback settings', icon: SettingsIcon, to: PLAYBACK_SETTINGS, settings: true }],
  [LIBRARY_PATH]: [{ label: 'Libraries', icon: LibrariesIcon, to: LIBRARY_PATH }, { label: 'Library settings', icon: SettingsIcon, to: LIBRARY_SETTINGS, settings: true }],
  [REQUESTS_PATH]: [
    { label: 'Requests', icon: RequestsIcon, to: REQUESTS_PATH },
    { label: 'Requests settings', icon: SettingsIcon, to: REQUESTS_SETTINGS, settings: true },
  ],
  [RELEASES_PATH]: [
    { label: 'Search', icon: SearchIcon, to: RELEASES_PATH },
    ...RELEASE_VIEWS.map((v) => ({ label: v.label, icon: v.icon ?? LayersIcon, to: `${RELEASES_PATH}/${v.id}` })),
  ],
  [DOWNLOAD_PATH]: [
    { label: 'Queue', icon: DownloadIcon, to: DOWNLOAD_PATH },
    ...DOWNLOAD_VIEWS.map((v) => ({ label: v.label, icon: v.icon ?? HistoryIcon, to: `${DOWNLOAD_PATH}/${v.id}`, ...(v.builtin && { builtin: true as const }) })),
  ],
  [APPS_PATH]: [
    { label: 'Sign-in apps', icon: AppsIcon, to: APPS_PATH },
    ...APPS_VIEWS.map((v) => ({ label: v.label, icon: v.icon ?? KeyIcon, to: `${APPS_PATH}/${v.id}` })),
  ],
}
