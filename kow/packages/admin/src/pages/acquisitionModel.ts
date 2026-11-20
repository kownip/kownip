/* The Acquisition page's logic with no screen: a quality profile as the editor holds it, the changes the editor
   makes to it, the checks moss repeats, and the size figures. A profile on the wire runs worst first (a later item
   ranks higher). The editor shows the best first, so a draft keeps the items best first and `toInput` reverses them. */
import { ApiError } from '@kow/shared'
import type { FormatScores, Quality, QualityProfile, QualityProfileInput, SizeLimits } from '../api/client'

export interface DraftItem {
  /** The group name. Absent for a step with one quality. */
  name?: string
  /** Quality keys. */
  qualities: string[]
  allowed: boolean
}

export interface Draft {
  name: string
  /** Best first. */
  items: DraftItem[]
  /** The index in `items` of the item that is good enough. */
  cutoff: number
  upgradeAllowed: boolean
  /** Kept as moss sent it: custom formats do not exist yet, so the editor does not change it. */
  formats: FormatScores
}

export const DEFAULT_FORMATS: FormatScores = { min: 0, cutoff: 0, min_upgrade: 1 }

/** What a new profile starts with: the HD qualities allowed, the WEB ones grouped, 1080p WEB as the cutoff. */
const STARTER_GROUPS: Record<string, string[]> = {
  'WEB 1080p': ['webdl-1080p', 'webrip-1080p'],
  'WEB 720p': ['webdl-720p', 'webrip-720p'],
}
const STARTER_ALLOWED = new Set(['hdtv-720p', 'bluray-720p', 'hdtv-1080p', 'bluray-1080p', ...Object.values(STARTER_GROUPS).flat()])

/** A new profile over every quality in the list (`qualities` runs worst first, as moss lists it). */
export function newDraft(qualities: Pick<Quality, 'key'>[]): Draft {
  const items: DraftItem[] = []
  const grouped = new Set<string>()
  for (const { key } of [...qualities].reverse()) {
    if (grouped.has(key)) continue
    const group = Object.entries(STARTER_GROUPS).find(([, keys]) => keys.includes(key))
    if (group) {
      group[1].forEach((k) => grouped.add(k))
      items.push({ name: group[0], qualities: group[1], allowed: true })
    } else {
      items.push({ qualities: [key], allowed: STARTER_ALLOWED.has(key) })
    }
  }
  const cutoff = Math.max(0, items.findIndex((i) => i.name === 'WEB 1080p'))
  return { name: '', items, cutoff, upgradeAllowed: true, formats: DEFAULT_FORMATS }
}

export function fromProfile(profile: QualityProfile): Draft {
  const items = profile.items.map((i) => ({ ...(i.name ? { name: i.name } : {}), qualities: [...i.qualities], allowed: i.allowed })).reverse()
  return {
    name: profile.name,
    items,
    cutoff: items.length - 1 - profile.cutoff,
    upgradeAllowed: profile.upgrade_allowed,
    formats: profile.formats ?? DEFAULT_FORMATS,
  }
}

export function toInput(draft: Draft): QualityProfileInput {
  return {
    name: draft.name.trim(),
    items: [...draft.items].reverse().map((i) => ({ ...(i.name ? { name: i.name.trim() } : {}), qualities: i.qualities, allowed: i.allowed })),
    cutoff: draft.items.length - 1 - draft.cutoff,
    upgrade_allowed: draft.upgradeAllowed,
    formats: draft.formats,
  }
}

/** Moves the item at `index` by `delta` places (negative is toward the best). The cutoff stays on its item. */
export function moveItem(draft: Draft, index: number, delta: number): Draft {
  const to = index + delta
  if (to < 0 || to >= draft.items.length || delta === 0) return draft
  const items = [...draft.items]
  const [moved] = items.splice(index, 1)
  items.splice(to, 0, moved!)
  const cutoff = draft.cutoff === index ? to : draft.cutoff >= Math.min(index, to) && draft.cutoff <= Math.max(index, to) ? draft.cutoff - Math.sign(delta) : draft.cutoff
  return { ...draft, items, cutoff }
}

/** Allows or refuses an item. Refusing the cutoff item moves the cutoff to the nearest allowed item, the worse
    one first, so what counted as good enough stays as close as it can. */
export function setAllowed(draft: Draft, index: number, allowed: boolean): Draft {
  const items = draft.items.map((item, i) => (i === index ? { ...item, allowed } : item))
  if (allowed || draft.cutoff !== index) return { ...draft, items }
  const worse = items.findIndex((item, i) => i > index && item.allowed)
  const better = items.map((item, i) => (i < index && item.allowed ? i : -1)).filter((i) => i >= 0).pop()
  return { ...draft, items, cutoff: worse >= 0 ? worse : better ?? index }
}

/** Makes an allowed item the cutoff. */
export function setCutoff(draft: Draft, index: number): Draft {
  return draft.items[index]?.allowed ? { ...draft, cutoff: index } : draft
}

/** Joins the item at `index` and the one below it into one group, so the two rank the same. */
export function groupWithNext(draft: Draft, index: number, nameOf: (key: string) => string): Draft {
  const a = draft.items[index]
  const b = draft.items[index + 1]
  if (!a || !b) return draft
  const label = (item: DraftItem) => item.name ?? nameOf(item.qualities[0] ?? '')
  const merged: DraftItem = { name: `${label(a)} / ${label(b)}`, qualities: [...a.qualities, ...b.qualities], allowed: a.allowed || b.allowed }
  const items = [...draft.items.slice(0, index), merged, ...draft.items.slice(index + 2)]
  const cutoff = draft.cutoff > index + 1 ? draft.cutoff - 1 : draft.cutoff >= index ? index : draft.cutoff
  return { ...draft, items, cutoff }
}

/** Splits a group into one item per quality, keeping the order inside it. A cutoff on the group moves to its
    worst quality: a file had to reach the group, and it still has to. */
export function ungroup(draft: Draft, index: number): Draft {
  const group = draft.items[index]
  if (!group || group.qualities.length < 2) return draft
  const singles = group.qualities.map((key) => ({ qualities: [key], allowed: group.allowed }))
  const items = [...draft.items.slice(0, index), ...singles, ...draft.items.slice(index + 1)]
  const cutoff = draft.cutoff > index ? draft.cutoff + singles.length - 1 : draft.cutoff === index ? index + singles.length - 1 : draft.cutoff
  return { ...draft, items, cutoff }
}

export function renameGroup(draft: Draft, index: number, name: string): Draft {
  return { ...draft, items: draft.items.map((item, i) => (i === index && item.name !== undefined ? { ...item, name } : item)) }
}

export type ProfileField = 'name' | 'items'
/** A mistake to show: beside `field` when it names one, above the buttons when it does not. */
export interface Problem { field?: ProfileField; text: string }

/** The rules moss checks, so a mistake costs no request. */
export function problemWith(draft: Draft): Problem | undefined {
  if (!draft.name.trim()) return { field: 'name', text: 'Give the profile a name.' }
  if (!draft.items.some((i) => i.allowed)) return { field: 'items', text: 'Allow at least one quality.' }
  const cutoff = draft.items[draft.cutoff]
  if (!cutoff?.allowed) return { field: 'items', text: 'Pick an allowed item as the cutoff.' }
  const names = draft.items.filter((i) => i.name !== undefined).map((i) => (i.name ?? '').trim().toLowerCase())
  if (names.some((n) => !n)) return { field: 'items', text: 'Give each group a name.' }
  if (new Set(names).size !== names.length) return { field: 'items', text: 'Two groups have the same name.' }
  return undefined
}

/** What moss said, by its code (API.md: branch on the code, never the message). */
export function refusalFor(error: unknown): Problem {
  if (error instanceof ApiError) {
    if (error.code === 'profile_name_taken') return { field: 'name', text: 'Another profile has that name.' }
    if (error.code === 'invalid_profile') {
      const reason = (error.details as { reason?: string } | undefined)?.reason
      if (reason === 'empty_name') return { field: 'name', text: 'Give the profile a name.' }
      if (reason === 'bad_group_name' || reason === 'unnamed_group') return { field: 'items', text: 'Give each group its own name.' }
      return { field: 'items', text: error.message }
    }
    if (error.code === 'invalid_size_limits') return { text: error.message }
    return { text: `moss refused the change (${error.code}).` }
  }
  return { text: "Couldn't reach moss. Is it running?" }
}

/** A short plain description of what the profile does, shown under the editor. */
export function summary(draft: Draft, nameOf: (key: string) => string): string {
  const label = (item: DraftItem) => item.name ?? nameOf(item.qualities[0] ?? '')
  const allowed = draft.items.filter((i) => i.allowed)
  if (allowed.length === 0) return 'No quality is allowed, so this profile takes nothing.'
  const cutoff = draft.items[draft.cutoff]
  const best = allowed[0]!
  const count = allowed.reduce((n, i) => n + i.qualities.length, 0)
  const takes = `Takes ${count === 1 ? label(best) : `${count} qualities, up to ${label(best)}`}.`
  if (!cutoff?.allowed) return takes
  if (!draft.upgradeAllowed) return `${takes} Replaces a file with a better quality until it reaches ${label(cutoff)}. Nothing else replaces a file.`
  return `${takes} Replaces a file with a better quality until it reaches ${label(cutoff)}, then with a repack or a better format.`
}

// --- size limits -------------------------------------------------------------

const MB_PER_GB = 1024

/** A size in MB as people read it: `850 MB`, `4.2 GB`. */
export function formatMegabytes(mb: number): string {
  if (mb < MB_PER_GB) return `${Math.round(mb)} MB`
  const gb = mb / MB_PER_GB
  return `${gb >= 100 ? Math.round(gb) : Math.round(gb * 10) / 10} GB`
}

/** The size range a quality's limits allow for `minutes` of runtime: `200 MB to 5.9 GB`, `from 200 MB`, or `Any size`. */
export function sizeRange(limits: SizeLimits, minutes: number): string {
  const low = limits.min * minutes
  const high = limits.max === null ? null : limits.max * minutes
  if (high === null) return low > 0 ? `From ${formatMegabytes(low)}` : 'Any size'
  return `${formatMegabytes(low)} to ${formatMegabytes(high)}`
}

/** A limit as the field shows it: a plain number, empty for none. */
export const limitText = (value: number | null) => (value === null || value === 0 ? '' : String(Math.round(value * 100) / 100))

/** Reads the three fields. Empty minimum means 0; empty preferred or maximum means none. `undefined` when a field is
    not a number of 0 or more, or the three are out of order, with the reason. */
export function readLimits(min: string, preferred: string, max: string): { limits: SizeLimits } | { error: string } {
  const read = (text: string): number | null | undefined => {
    const t = text.trim()
    if (t === '') return null
    const n = Number(t)
    return Number.isFinite(n) && n >= 0 ? n : undefined
  }
  const lo = read(min)
  const mid = read(preferred)
  const hi = read(max)
  if (lo === undefined || mid === undefined || hi === undefined) return { error: 'Use a number of 0 or more.' }
  const limits: SizeLimits = { min: lo ?? 0, preferred: mid === 0 ? null : mid, max: hi === 0 ? null : hi }
  if (limits.preferred !== null && limits.min > limits.preferred) return { error: 'The minimum is above the preferred size.' }
  if (limits.max !== null && limits.min > limits.max) return { error: 'The minimum is above the maximum.' }
  if (limits.preferred !== null && limits.max !== null && limits.preferred > limits.max) return { error: 'The preferred size is above the maximum.' }
  return { limits }
}

export const sameLimits = (a: SizeLimits, b: SizeLimits) => a.min === b.min && a.preferred === b.preferred && a.max === b.max

/** The runtimes the size table shows the range for. */
export const EPISODE_MINUTES = 45
export const FILM_MINUTES = 110
