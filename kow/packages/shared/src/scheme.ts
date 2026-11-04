/** The colour schemes a person can choose from. Only these; the tokens for each are in tokens/schemes.css. */
export const SCHEMES = [
  { id: 'moss', label: 'Moss' },
  { id: 'ocean', label: 'Ocean' },
  { id: 'canyon', label: 'Canyon' },
  { id: 'nebula', label: 'Nebula' },
  { id: 'blossom', label: 'Blossom' },
] as const

export type SchemeId = (typeof SCHEMES)[number]['id']
export const DEFAULT_SCHEME: SchemeId = 'moss'
const KEY = 'kow-scheme'

/** Ids a scheme went by before it was renamed, so a choice saved under one still applies. */
const RENAMED: Record<string, SchemeId> = { amber: 'canyon', violet: 'nebula', rose: 'blossom' }

const isScheme = (v: unknown): v is SchemeId => SCHEMES.some((s) => s.id === v)

/** The scheme the person chose. needs moss: a per-user preference (`appearance`), kept in this browser for now. */
export function readScheme(): SchemeId {
  try {
    const v = localStorage.getItem(KEY)
    if (isScheme(v)) return v
    return (v && RENAMED[v]) || DEFAULT_SCHEME
  } catch {
    return DEFAULT_SCHEME // blocked storage keeps the default
  }
}

/** Puts the scheme on <html>, where the token blocks and the backdrop canvas pick it up. */
export function applyScheme(id: SchemeId) {
  document.documentElement.setAttribute('data-scheme', id)
}

/** Applies the saved scheme before the first render, so there is no flash of the default colours. */
export function installScheme() {
  applyScheme(readScheme())
}

export function saveScheme(id: SchemeId) {
  applyScheme(id)
  try {
    localStorage.setItem(KEY, id)
  } catch {
    /* blocked storage: the choice lasts until the page closes */
  }
}
