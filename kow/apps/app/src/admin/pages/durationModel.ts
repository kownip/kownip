export type DurationUnit = 'seconds' | 'minutes' | 'hours' | 'days'

export const UNIT_SECONDS: Record<DurationUnit, number> = { seconds: 1, minutes: 60, hours: 3600, days: 86400 }
export const UNIT_ORDER: DurationUnit[] = ['days', 'hours', 'minutes', 'seconds']

const PART = /(\d+(?:\.\d+)?)(ns|us|µs|ms|s|m|h)/g
const PART_SECONDS: Record<string, number> = { ns: 1e-9, us: 1e-6, 'µs': 1e-6, ms: 1e-3, s: 1, m: 60, h: 3600 }

/** Seconds in a moss duration such as `6h0m0s` or `90m`, or undefined when the text is not one. */
export function durationSeconds(text: string): number | undefined {
  const t = text.trim()
  if (!t || t.replace(PART, '') !== '') return undefined
  let total = 0
  for (const m of t.matchAll(PART)) total += Number(m[1]) * (PART_SECONDS[m[2] ?? ""] ?? 0)
  return total
}

/** The largest unit that divides `seconds` evenly, so `24h0m0s` reads "1 day" and `90m` reads "90 minutes". */
export function splitDuration(seconds: number): { amount: number; unit: DurationUnit } {
  if (seconds > 0) {
    for (const unit of UNIT_ORDER) {
      const size = UNIT_SECONDS[unit]
      if (seconds % size === 0) return { amount: seconds / size, unit }
    }
  }
  return { amount: seconds, unit: 'seconds' }
}

/** The moss duration for a number and a unit. moss has no day unit, so a day is 24 hours. */
export function joinDuration(amount: number, unit: DurationUnit): string {
  if (unit === 'days') return `${amount * 24}h`
  return `${amount}${{ hours: 'h', minutes: 'm', seconds: 's' }[unit]}`
}
