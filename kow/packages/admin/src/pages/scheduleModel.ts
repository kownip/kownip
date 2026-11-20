/** Ready-made schedules the input offers. `value` is what moss stores. */
export interface SchedulePreset { value: string; label: string }

export const SCHEDULE_PRESETS: SchedulePreset[] = [
  { value: '1h', label: 'Every hour' },
  { value: '6h', label: 'Every 6 hours' },
  { value: '12h', label: 'Every 12 hours' },
  { value: '@daily', label: 'Every day at midnight' },
  { value: '0 3 * * *', label: 'Every day at 03:00' },
  { value: '0 3 * * 0', label: 'Every Sunday at 03:00' },
]

export const MANUAL_PRESET: SchedulePreset = { value: 'manual', label: 'Manual only' }
export const CUSTOM = 'custom'

/** The preset that `text` equals, or CUSTOM when none does. */
export function presetFor(text: string, allowManual: boolean): string {
  const t = text.trim()
  if (allowManual && t === MANUAL_PRESET.value) return t
  return SCHEDULE_PRESETS.find((p) => p.value === t)?.value ?? CUSTOM
}

/** A schedule in the words the library list uses: a preset label, or the text as stored. */
export function describeSchedule(text: string): string {
  const t = text.trim()
  if (t === MANUAL_PRESET.value || t === '') return MANUAL_PRESET.label
  return SCHEDULE_PRESETS.find((p) => p.value === t)?.label ?? t
}

/** What `POST /api/v1/admin/schedules/check` answers for a valid schedule. */
export interface ScheduleCheck {
  schedule: string
  kind: 'interval' | 'cron' | 'manual'
  time_zone: string
  next_runs: string[]
}
