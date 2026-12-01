// The admin reads and writes of the title editing dialogs (Manage files, History, Edit, Delete), and the text for the
// refusals that moss sends to them.
import { ApiError, describeError, request, type components } from '@kow/shared'
import { ADMIN } from './Monitoring'

export type TitleKind = 'movie' | 'series'
export type TitleRef = { kind: TitleKind; id: string; title: string }
export type TitleFile = components['schemas']['TitleFile']
export type FileHealth = components['schemas']['FileHealth']
export type HistoryEntry = components['schemas']['HistoryEntry']
export type SeriesSettings = components['schemas']['SeriesSettings']
export type MovieSettings = components['schemas']['MovieSettings']
export type SeriesSettingsPatch = components['schemas']['SeriesSettingsPatch']
export type MovieSettingsPatch = components['schemas']['MovieSettingsPatch']
export type TagUse = components['schemas']['TagUse']
type Quality = components['schemas']['Quality']
type QualityProfile = components['schemas']['QualityProfile']
export type DeleteFilesResult = { deleted: string[]; missing: string[]; failed: Array<{ id: string; reason: string }> }

const id = (s: string) => encodeURIComponent(s)
/** `/api/v1/admin/series/<id>` or `/api/v1/admin/movies/<id>`. */
export const titlePath = (t: { kind: TitleKind; id: string }) => `${ADMIN}/${t.kind === 'series' ? 'series' : 'movies'}/${id(t.id)}`

export const filesKey = (t: { kind: TitleKind; id: string }) => ['title-files', t.kind, t.id] as const
export const historyKey = (t: { kind: TitleKind; id: string }) => ['title-history', t.kind, t.id] as const
export const settingsKey = (t: { kind: TitleKind; id: string }) => [t.kind === 'series' ? 'series-settings' : 'movie-settings', t.id] as const
export const TAGS_KEY = ['admin-tags'] as const

export const loadFiles = (t: TitleRef) => request<{ items: TitleFile[] }>(`${titlePath(t)}/files`)
export const loadHistory = (t: TitleRef, cursor?: string) =>
  request<{ items: HistoryEntry[]; next_cursor: string | null }>(`${titlePath(t)}/history?limit=50${cursor ? `&cursor=${id(cursor)}` : ''}`)
export const loadSettings = (t: TitleRef) => request<SeriesSettings | MovieSettings>(`${titlePath(t)}/settings`)
export const loadTags = () => request<{ items: TagUse[] }>(`${ADMIN}/tags`)
export const loadQualities = () => request<{ items: Quality[] }>(`${ADMIN}/qualities`)
export const loadProfiles = () => request<{ items: QualityProfile[] }>(`${ADMIN}/quality-profiles`)

export const updateFile = (fileId: string, body: { quality?: string; languages?: string[]; release_group?: string | null }) =>
  request<TitleFile>(`${ADMIN}/files/${id(fileId)}`, { method: 'PATCH', body })
/** Runs a Usenet stream file's health check now. It can take minutes. `health` is null when the check's action removed
    the file. 409 `already_running` when a check of the file runs. */
export const checkFileHealth = (fileId: string) =>
  request<{ file_id: string; health: FileHealth | null }>(`${ADMIN}/files/${id(fileId)}/health-check`, { method: 'POST' })
export const deleteFiles = (ids: string[]) => request<DeleteFilesResult>(`${ADMIN}/files/delete`, { method: 'POST', body: { ids } })
export const markFailed = (historyId: string) => request<void>(`${ADMIN}/history/${id(historyId)}/failed`, { method: 'POST' })
/** The settings after the change, or the move job when a new path started one (202). */
export const saveSettings = (t: TitleRef, body: SeriesSettingsPatch | MovieSettingsPatch) =>
  request<SeriesSettings | MovieSettings | { id: string; promoted: boolean }>(`${titlePath(t)}/settings`, { method: 'PATCH', body })
export const deleteTitle = (t: TitleRef, opts: { deleteFiles: boolean; exclude: boolean }) =>
  request<void>(`${titlePath(t)}?delete_files=${opts.deleteFiles}&exclude=${opts.exclude}`, { method: 'DELETE' })

/* ---- tags: moss's rule, so a bad tag is refused before Save ---- */

export const MAX_TAGS = 50
export const normalizeTag = (raw: string) => raw.trim().toLowerCase()
/** Why moss would refuse the tag (after `normalizeTag`), or null when it is valid. */
export function tagProblem(tag: string): string | null {
  if (tag.length === 0) return 'Error: a tag cannot be empty.'
  if (tag.length > 40) return 'Error: a tag can have at most 40 characters.'
  if (!/^[a-z0-9-]+$/.test(tag)) return 'Error: use only the letters a to z, the digits 0 to 9 and "-".'
  return null
}

/* ---- refusals ---- */

/** The field a 400 names (`details.field`), if any. */
export function refusedField(err: unknown): string | undefined {
  if (!(err instanceof ApiError) || !err.details || typeof err.details !== 'object') return undefined
  const field = (err.details as { field?: unknown }).field
  return typeof field === 'string' ? field : undefined
}

const CODE_TEXT: Record<string, string> = {
  files_not_writable: 'kownip cannot write to the library folder. Nothing changed on disk.',
  library_busy: 'The library is busy with a scan, a metadata refresh or a move. Try again when it is done.',
  history_not_failable: 'This entry cannot be marked failed. Only a grab or an import of a download that has not failed can.',
}

/** The text for a refusal, for the dialog that sent the request. */
export function refusalText(err: unknown, fallback: string): string {
  if (err instanceof ApiError) {
    if (err.code === 'folder_taken') {
      const path = (err.details as { path?: unknown } | undefined)?.path
      return `The folder ${typeof path === 'string' ? `"${path}" ` : ''}holds other files. Choose another folder.`
    }
    if (CODE_TEXT[err.code]) return CODE_TEXT[err.code]!
  }
  return describeError(err, fallback).message
}

/** The files a `files_not_deleted` refusal lists, as "path: reason". Empty for any other error. */
export function filesNotDeleted(err: unknown): string[] {
  if (!(err instanceof ApiError) || err.code !== 'files_not_deleted') return []
  const failed = (err.details as { failed?: unknown } | undefined)?.failed
  if (!Array.isArray(failed)) return []
  return failed.map((f: { path?: unknown; reason?: unknown }) => `${String(f.path ?? '')}: ${String(f.reason ?? '')}`)
}

export function formatSize(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`
  return `${Math.max(1, Math.round(bytes / 1e6))} MB`
}

/** "S01E02", or "Special 2" for season 0. */
export const episodeCode = (season: number, number: number) =>
  season === 0 ? `Special ${number}` : `S${String(season).padStart(2, '0')}E${String(number).padStart(2, '0')}`
