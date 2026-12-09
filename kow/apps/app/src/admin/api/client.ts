import { request, type components, type paths } from '@kow/shared'

type OkJson<T> = T extends { responses: { 200: { content: { 'application/json': infer B } } } }
  ? B
  : never

export type LiveLogEntry = components['schemas']['LiveLogEntry']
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

export type TranscodeHardware = components['schemas']['TranscodeHardware']
export type TranscodeBackend = components['schemas']['TranscodeBackend']
export const getTranscodeHardware = () => request<TranscodeHardware>('/api/v1/admin/transcode/hardware')
export const getSettings = () => request<ServerSettings>('/api/v1/admin/config')
export const patchSettings = (patch: SettingsPatch) =>
  request<ServerSettings>('/api/v1/admin/config', { method: 'PATCH', body: patch })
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
