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

/** moss writes whole hours as "6h0m0s"; the presets say "6h". Same schedule, shorter text. */
function shortText(text: string): string {
  const t = text.trim()
  const hours = /^(\d+)h(?:0m)?(?:0s)?$/.exec(t)
  return hours ? `${hours[1]}h` : t
}

/** The preset that `text` equals, or CUSTOM when none does. */
export function presetFor(text: string, allowManual: boolean): string {
  const t = shortText(text)
  if (allowManual && t === MANUAL_PRESET.value) return t
  return SCHEDULE_PRESETS.find((p) => p.value === t)?.value ?? CUSTOM
}

/** A schedule in the words the library list uses: a preset label, or the text as stored. */
export function describeSchedule(text: string): string {
  const t = shortText(text)
  if (t === MANUAL_PRESET.value || t === '') return MANUAL_PRESET.label
  return SCHEDULE_PRESETS.find((p) => p.value === t)?.label ?? t
}
