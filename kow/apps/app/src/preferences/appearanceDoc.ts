import type { components } from '@kow/shared'
import { loadPreference, savePreference } from '../queries/preferences'

/** The viewer's `appearance` preference document on moss: scheme and poster size (which follow the user through
    `preferences/follow/`) and the two keyboard flags, which this module reads and writes. A save changes only the fields it
    names and keeps every other field of the stored document. */
export type AppearanceDoc = components['schemas']['AppearancePreference']

const KEY = 'appearance'

/** The stored document; none stored (404) is an empty one. */
export async function loadAppearanceDoc(): Promise<AppearanceDoc> {
  return (await loadPreference<AppearanceDoc>(KEY)) ?? { version: 1 }
}

/** Merge a change into the document and keep everything else in it (the colour scheme, whatever a newer client
    wrote). Returns the document as saved. */
export async function saveAppearance(change: Partial<Omit<AppearanceDoc, 'version'>>): Promise<AppearanceDoc> {
  const doc = await loadAppearanceDoc()
  const next: AppearanceDoc = { ...doc, ...change, version: 1 }
  await savePreference(KEY, next)
  return next
}
