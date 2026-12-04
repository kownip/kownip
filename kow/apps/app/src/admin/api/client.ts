import { ApiError, request, type components, type paths } from '@kow/shared'

export type Library = components['schemas']['Library']
export type LibraryCreate = components['schemas']['LibraryCreate']
export type LibraryPatch = components['schemas']['LibraryPatch']
export type DirectoryListing = components['schemas']['DirectoryListing']
export type LibraryImport = components['schemas']['LibraryImport']
export type LibraryImportPreview = components['schemas']['LibraryImportPreview']
export type LibraryImportCandidate = LibraryImportPreview['items'][number]
export type LibraryImportResults = components['schemas']['LibraryImportResult']

type OkJson<T> = T extends { responses: { 200: { content: { 'application/json': infer B } } } }
  ? B
  : never

export type HealthResponse = OkJson<paths['/healthz']['get']>
export type LibraryList = OkJson<paths['/api/v1/libraries']['get']>
export type JobList = OkJson<paths['/api/v1/jobs']['get']>
export type ActivityList = OkJson<paths['/api/v1/activity']['get']>
export type Job = components['schemas']['Job']
export type JobLogs = components['schemas']['JobLogs']
export type JobLogEntry = components['schemas']['JobLogEntry']
/** A start route's answer: the job, plus whether an active job of the same kind and key was raised instead. */
export type JobStarted = components['schemas']['JobStarted']
export type Task = components['schemas']['Task']
export type TaskState = Task['state']
export type Priority = Job['priority']
export type Queue = components['schemas']['Queue']
export type QueueLane = Queue['lanes'][number]
export type LiveLogEntry = components['schemas']['LiveLogEntry']
export type LibraryFile = components['schemas']['LibraryFile']
export type LibraryFileState = LibraryFile['state']
export type TitleMetadata = components['schemas']['TitleMetadata']
export interface LibraryFiles { items: LibraryFile[]; total: number; next_after?: string }
export type ActivityEvent = components['schemas']['ActivityEvent']
export type Dashboard = components['schemas']['Dashboard']
/* A library's titles (`listTitles` in moss 0.17). The pinned spec predates it and still has the separate movie and
   series lists, so the shapes are written out here from moss's api/openapi.yaml. Replace them with the generated
   types when the pin moves. */
export interface TitleBase {
  id: string
  metadata_id: string | null
  title: string
  year?: number
  content_rating?: string
  genres: string[]
  /** A path on moss, absent until metadata has been fetched. */
  poster_url?: string
  playable: boolean
  added_at: string
}
export interface MovieTitle extends TitleBase { kind: 'movie'; runtime_s?: number }
export interface SeriesTitle extends TitleBase { kind: 'series' }
/** Movies for a `movies` library, series for a `shows` library; never mixed. */
export type Title = MovieTitle | SeriesTitle
/** One page of a library's titles: `next_cursor` is null on the last page. */
export interface TitlesPage { items: Title[]; next_cursor: string | null }
export type LibraryCounts = NonNullable<Dashboard['library_counts']>[number]

/* Server settings (`getConfig` and `patchConfig` in moss 0.16). The pinned spec predates them, so the
   shapes are written out here from moss's api/openapi.yaml. Replace these with the generated types
   when the pin moves; that move also renames the job states and makes some job fields optional. */
export type SettingType = 'integer' | 'string' | 'duration' | 'schedule' | 'enum' | 'path' | 'secret'
export type SettingValue = number | string
export interface ServerSetting {
  key: string
  type: SettingType
  value?: SettingValue
  /** Only on secret rows: whether one is configured. */
  set?: boolean
  source: 'file' | 'stored' | 'env' | 'default'
  default?: SettingValue
  writable: boolean
  restart_required: boolean
  minimum?: number
  options?: string[]
  description: string
  /** moss's own judgement; every item carries it since spec 0.28.0. settingsModel.ts is the fallback for an older moss. */
  advanced?: boolean
}
export interface ServerSettings {
  items: ServerSetting[]
  /** The last address that sent X-Forwarded-For but is not a trusted proxy. */
  untrusted_proxy?: string
}
/** Keys to change; `null` resets a key to its environment value or default. */
export type SettingsPatch = Record<string, SettingValue | null>

export const getHealth = () => request<HealthResponse>('/healthz')
export const listLibraries = () => request<LibraryList>('/api/v1/libraries')
/** A library's titles, one page at a time, ordered by sort title. `q` searches titles. */
export function listTitles(library: Pick<Library, 'id'>, page: { q?: string; cursor?: string; limit?: number }) {
  const params = new URLSearchParams()
  params.set('limit', String(page.limit ?? 60))
  if (page.q) params.set('q', page.q.slice(0, 200))
  if (page.cursor) params.set('cursor', page.cursor)
  return request<TitlesPage>(`/api/v1/libraries/${encodeURIComponent(library.id)}/titles?${params}`)
}
export const createLibrary = (input: LibraryCreate) =>
  request<Library>('/api/v1/libraries', { method: 'POST', body: input })
/** The subdirectories of a host folder; omit `path` for `/`. Loopback-only until accounts exist. */
export const listDirectories = (path?: string) =>
  request<DirectoryListing>(`/api/v1/admin/fs${path ? `?path=${encodeURIComponent(path)}` : ''}`)
/** The subfolders of `path` as candidate libraries, each with a guessed kind. Writes nothing. */
export const previewLibraryImport = (path: string) =>
  request<LibraryImportPreview>(`/api/v1/libraries/import/preview?path=${encodeURIComponent(path)}`)
export const importLibraries = (input: LibraryImport) =>
  request<LibraryImportResults>('/api/v1/libraries/import', { method: 'POST', body: input })
export const listJobs = () => request<JobList>('/api/v1/jobs')
export const getJob = (id: string) => request<Job>(`/api/v1/jobs/${encodeURIComponent(id)}`)
export const scanLibrary = (id: string) =>
  request<JobStarted>(`/api/v1/libraries/${encodeURIComponent(id)}/scan`, { method: 'POST' })
export const refreshLibraryMetadata = (id: string) =>
  request<JobStarted>(`/api/v1/libraries/${encodeURIComponent(id)}/metadata/refresh`, { method: 'POST' })
/** Rebuilds the search index: a job of kind `reindex`, key `search`. */
export const reindexSearch = () => request<JobStarted>('/api/v1/admin/search/reindex', { method: 'POST' })
export const cancelJob = (id: string) =>
  request<Job>(`/api/v1/jobs/${encodeURIComponent(id)}/cancel`, { method: 'POST' })
/** "Run now": raises a queued, running or paused job to `requested`. Only ever raises. */
export const promoteJob = (id: string) =>
  request<Job>(`/api/v1/jobs/${encodeURIComponent(id)}/promote`, { method: 'POST', body: { priority: 'requested' } })
/** A job's stored tasks in one state; moss deletes a task that succeeded, so `failed` is the useful one. */
export const listJobTasks = (id: string, state: TaskState = 'failed', limit = 100) =>
  request<{ items: Task[] }>(`/api/v1/jobs/${encodeURIComponent(id)}/tasks?state=${state}&limit=${limit}`)
export const getTask = (id: string) => request<Task>(`/api/v1/tasks/${encodeURIComponent(id)}`)
/** Puts a failed task back in the queue at `requested`, attempts reset. */
export const retryTask = (id: string) =>
  request<Task>(`/api/v1/tasks/${encodeURIComponent(id)}/retry`, { method: 'POST' })
/** The scheduler's lanes (used and size) and the tasks waiting at each priority. */
export const getQueue = () => request<Queue>('/api/v1/admin/queue')
/** One title's stored provider record. `id` is the metadata id, not a movie or series id. */
export const getTitleMetadata = (id: string) => request<TitleMetadata>(`/api/v1/metadata/${encodeURIComponent(id)}`)
/** Queues a refresh task for each movie or series that uses the stored record. */
export const refreshTitleMetadata = (id: string) =>
  request<{ queued: number }>(`/api/v1/metadata/${encodeURIComponent(id)}/refresh`, { method: 'POST' })
/** A library's files that have no probe result (`unprobed`, which includes the failed) or only the failed ones. */
export function listLibraryFiles(id: string, q: { state?: LibraryFileState; after?: string; limit?: number } = {}) {
  const params = new URLSearchParams({ state: q.state ?? 'unprobed', limit: String(q.limit ?? 100) })
  if (q.after) params.set('after', q.after)
  return request<LibraryFiles>(`/api/v1/libraries/${encodeURIComponent(id)}/files?${params}`)
}
/** A job's log ring, oldest first. `limit` is moss's maximum (500); a job's log is bounded by it. */
export const getJobLogs = (id: string, q: { after?: number; limit?: number } = {}) =>
  request<JobLogs>(`/api/v1/jobs/${encodeURIComponent(id)}/logs?after=${q.after ?? 0}&limit=${q.limit ?? 500}`)
export const updateLibrary = (id: string, patch: LibraryPatch) =>
  request<Library>(`/api/v1/libraries/${encodeURIComponent(id)}`, { method: 'PATCH', body: patch })
export type LibraryFilesDeleted = components['schemas']['LibraryFilesDeleted']
/** Removes the library; with `deleteFiles` moss also deletes the media it tracks and answers with the counts. */
export const deleteLibrary = (id: string, deleteFiles = false) =>
  request<LibraryFilesDeleted | undefined>(
    `/api/v1/libraries/${encodeURIComponent(id)}${deleteFiles ? '?delete_files=true' : ''}`,
    { method: 'DELETE' },
  )
export const getDashboard = (q: { jobs: number; activity: number }) =>
  request<Dashboard>(`/api/v1/admin/dashboard?jobs=${q.jobs}&activity=${q.activity}`)
export type TranscodeHardware = components['schemas']['TranscodeHardware']
export type TranscodeBackend = components['schemas']['TranscodeBackend']
export const getTranscodeHardware = () => request<TranscodeHardware>('/api/v1/admin/transcode/hardware')
export const getSettings = () => request<ServerSettings>('/api/v1/admin/config')
export const patchSettings = (patch: SettingsPatch) =>
  request<ServerSettings>('/api/v1/admin/config', { method: 'PATCH', body: patch })
export const listActivity = (limit = 20) => request<ActivityList>(`/api/v1/activity?limit=${limit}`)

/** The latest scan job for a library, or null when none has run (moss answers 404 not_found). */
export async function getLatestScan(libraryId: string): Promise<Job | null> {
  try {
    return await request<Job>(`/api/v1/libraries/${encodeURIComponent(libraryId)}/scan`)
  } catch (error) {
    if (error instanceof ApiError && error.status === 404) return null
    throw error
  }
}

/* Quality list, size limits and quality profiles (`/api/v1/admin/qualities`, `/admin/quality-profiles`). */
export type Quality = components['schemas']['Quality']
export type SizeLimits = components['schemas']['SizeLimits']
export type QualityProfileSize = components['schemas']['QualityProfileSize']
export type QualityProfile = components['schemas']['QualityProfile']
export type QualityProfileInput = components['schemas']['QualityProfileInput']
export type QualityProfileItem = components['schemas']['QualityProfileItem']
export type FormatScores = components['schemas']['FormatScores']

const QUALITIES = '/api/v1/admin/qualities'
const PROFILES = '/api/v1/admin/quality-profiles'

export const listQualities = () => request<{ items: Quality[] }>(QUALITIES)
export const setQualityLimits = (key: string, limits: SizeLimits) =>
  request<Quality>(`${QUALITIES}/${encodeURIComponent(key)}`, { method: 'PUT', body: limits })
export const setQualityTitle = (key: string, title: string) =>
  request<Quality>(`${QUALITIES}/${encodeURIComponent(key)}/title`, { method: 'PUT', body: { title } })
export const resetQualityLimits = (key: string) =>
  request<undefined>(`${QUALITIES}/${encodeURIComponent(key)}`, { method: 'DELETE' })
export const listQualityProfiles = () => request<{ items: QualityProfile[] }>(PROFILES)
export const createQualityProfile = (profile: QualityProfileInput) =>
  request<QualityProfile>(PROFILES, { method: 'POST', body: profile })
export const replaceQualityProfile = (id: string, profile: QualityProfileInput) =>
  request<QualityProfile>(`${PROFILES}/${encodeURIComponent(id)}`, { method: 'PUT', body: profile })
export const deleteQualityProfile = (id: string) =>
  request<undefined>(`${PROFILES}/${encodeURIComponent(id)}`, { method: 'DELETE' })

/* Custom formats and the release test (`/api/v1/admin/custom-formats`, `/admin/custom-format-tests`). */
export type CustomFormat = components['schemas']['CustomFormat']
export type CustomFormatInput = components['schemas']['CustomFormatInput']
export type FormatCondition = components['schemas']['FormatCondition']
export type FormatScore = components['schemas']['FormatScore']
export type CustomFormatTest = components['schemas']['CustomFormatTest']
export interface CustomFormatTestInput { name: string; size_bytes?: number | null; flags?: string[]; format?: CustomFormatInput }

const FORMATS = '/api/v1/admin/custom-formats'

export const listCustomFormats = () => request<{ items: CustomFormat[] }>(FORMATS)
export const createCustomFormat = (format: CustomFormatInput) =>
  request<CustomFormat>(FORMATS, { method: 'POST', body: format })
export const replaceCustomFormat = (id: string, format: CustomFormatInput) =>
  request<CustomFormat>(`${FORMATS}/${encodeURIComponent(id)}`, { method: 'PUT', body: format })
export const deleteCustomFormat = (id: string) =>
  request<undefined>(`${FORMATS}/${encodeURIComponent(id)}`, { method: 'DELETE' })
export const testCustomFormats = (input: CustomFormatTestInput) =>
  request<CustomFormatTest>('/api/v1/admin/custom-format-tests', { method: 'POST', body: input })

/** What moss says about a valid schedule: the stored text, its kind, the time zone and the next runs. */
export type ScheduleCheck = OkJson<paths['/api/v1/admin/schedules/check']['post']>

/** Check a schedule text without storing it. A bad text is a 400 whose message says what is wrong. */
export function checkSchedule(schedule: string, allowManual: boolean) {
  return request<ScheduleCheck>('/api/v1/admin/schedules/check', {
    method: 'POST',
    body: { schedule, allow_manual: allowManual },
  })
}

/* File naming and renaming (`/api/v1/admin/naming`, `/admin/libraries/{id}/rename-preview` and `/rename`). */
export type NamingConfig = components['schemas']['NamingConfig']
export type NamingSettings = components['schemas']['NamingSettings']
export type NamingTest = components['schemas']['NamingTest']
export type RenamePreview = components['schemas']['RenamePreview']
export type RenameItem = components['schemas']['RenameItem']
export type RenameResult = components['schemas']['RenameResult']

const NAMING = '/api/v1/admin/naming'

export const getNaming = () => request<NamingSettings>(NAMING)
export const setNaming = (config: NamingConfig) => request<NamingSettings>(NAMING, { method: 'PUT', body: config })
/** The names a config makes for moss's sample movie and episode. Nothing is saved. */
export const testNaming = (config: NamingConfig) =>
  request<NamingTest>(`${NAMING}/test`, { method: 'POST', body: { config } })
/** What a rename of the library would do. Nothing changes; the plan is good for ten minutes. */
export const previewRename = (libraryId: string, folders: boolean) =>
  request<RenamePreview>(`/api/v1/admin/libraries/${encodeURIComponent(libraryId)}/rename-preview`, { method: 'POST', body: { folders } })
/** Do the `move` items of a plan. A plan is used once. */
export const applyRename = (libraryId: string, planId: string) =>
  request<RenameResult>(`/api/v1/admin/libraries/${encodeURIComponent(libraryId)}/rename`, { method: 'POST', body: { plan_id: planId } })
