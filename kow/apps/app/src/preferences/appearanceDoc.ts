import { request } from '@kow/shared'

/** The viewer's `appearance` preference document on moss. moss stores it as it is and reads nothing inside, so every
    appearance setting of the client lives in this one document: read it, change a field, write it all back. */
export type AppearanceDoc = {
  version: number
  /** Whether the floating `?` button (keyboard shortcuts) is shown. Absent means shown. */
  keyboardHelpButton?: boolean
  /** Disable contextual keyboard tips on all devices. Absent means enabled. */
  keyboardTipsDisabled?: boolean
  [key: string]: unknown
}

const PATH = '/api/v1/me/preferences/appearance'

/** The stored document; none stored (404) is an empty one. */
export async function loadAppearanceDoc(): Promise<AppearanceDoc> {
  try {
    return (await request<{ value: AppearanceDoc }>(PATH)).value
  } catch (err) {
    if (err && typeof err === 'object' && 'status' in err && err.status === 404) return { version: 1 }
    throw err
  }
}

/** Merge a change into the document and keep everything else in it (the colour scheme, whatever a newer client
    wrote). Returns the document as saved. */
export async function saveAppearance(change: Partial<Omit<AppearanceDoc, 'version'>>): Promise<AppearanceDoc> {
  const doc = await loadAppearanceDoc()
  const next = { ...doc, ...change, version: Math.max(doc.version || 1, 1) }
  await request(PATH, { method: 'PUT', body: { value: next } })
  return next
}
