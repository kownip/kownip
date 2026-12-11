// Runtime config. dist/config.json is fetched once at startup, relative to the page, so it
// works under any path and can be replaced per deployment without rebuilding.
// Missing or unreadable file, or no answer in time, means the defaults: same origin, spec paths as they are.
export interface KowConfig {
  /** Prefix for API requests, no trailing slash. "" means the page's own origin. */
  apiBase: string
}

const defaults: KowConfig = { apiBase: '' }

/** How long `loadConfig` waits for `config.json`. The app does not start until it settles. */
export const CONFIG_TIMEOUT_MS = 5_000

let current: KowConfig = defaults

export function getConfig(): KowConfig {
  return current
}

export async function loadConfig(): Promise<KowConfig> {
  try {
    const res = await fetch('./config.json', { cache: 'no-store', signal: AbortSignal.timeout(CONFIG_TIMEOUT_MS) })
    if (res.ok) {
      const body: unknown = await res.json()
      if (typeof body === 'object' && body !== null && 'apiBase' in body) {
        const apiBase = (body as { apiBase: unknown }).apiBase
        if (typeof apiBase === 'string') current = { apiBase: apiBase.replace(/\/+$/, '') }
      }
    }
  } catch {
    // keep defaults
  }
  return current
}
