/* Mock mode is chosen outside React, from the URL, and remembered for the tab. With ?mock the
   only thing that changes is where HTTP goes: installMockServer() wraps fetch so moss API calls are
   answered by the in-browser server, while everything else (config.json, images) still goes to the
   network. The UI is the same React tree either way, so mock mode adds no second screen.

   Accepted forms: ?mock, ?mock=1 in the normal query or in the hash query (#/libraries?mock),
   which survives hash navigation; ?mock=0 and ?mock=off turn it off and clear the tab's memory. */

import { serveMock } from './server'

const STORAGE_KEY = 'kow.mock'

let nativeFetch: typeof globalThis.fetch | undefined

function hashQuery(hash: string): string {
  const at = hash.indexOf('?')
  return at >= 0 ? hash.slice(at + 1) : ''
}

function readFlag(value: string | null): boolean | null {
  if (value === null) return null
  const normalized = value.toLowerCase()
  if (['0', 'false', 'off', 'no'].includes(normalized)) return false
  return true
}

function readSession(): string | null {
  try {
    return sessionStorage.getItem(STORAGE_KEY)
  } catch {
    return null
  }
}

function remember(on: boolean): void {
  try {
    if (on) sessionStorage.setItem(STORAGE_KEY, '1')
    else sessionStorage.removeItem(STORAGE_KEY)
  } catch {
    // storage can be unavailable; the flag in the URL still works for this load
  }
}

/** Whether this tab asked for mock mode. Calling it persists or clears the flag as a side effect. */
export function isMockRequested(): boolean {
  let explicit: boolean | null = null
  for (const query of [window.location.search, hashQuery(window.location.hash)]) {
    const params = new URLSearchParams(query)
    if (!params.has('mock')) continue
    const on = readFlag(params.get('mock'))
    if (on === false) {
      explicit = false
      break
    }
    explicit = true
  }
  if (explicit === false) {
    remember(false)
    return false
  }
  if (explicit === true) {
    remember(true)
    return true
  }
  return readSession() === '1'
}

/**
 * Install the mock server if this tab asked for it. Idempotent: a second call is a no-op. Returns
 * whether mock mode is on, so the caller can tell without parsing the URL again.
 */
export function installMockServer(): boolean {
  if (!isMockRequested()) return false
  document.documentElement.dataset.mock = 'true'
  if (nativeFetch) return true
  const passthrough = globalThis.fetch
  nativeFetch = passthrough
  globalThis.fetch = async (input, init) => {
    const href =
      typeof input === 'string' ? input : input instanceof URL ? input.href : input.url
    const served = await serveMock(href, init)
    return served ?? passthrough(input, init)
  }
  return true
}

/** Restore the real fetch. Tests use this; the app installs once and never removes it. */
export function uninstallMockServer(): void {
  if (nativeFetch) globalThis.fetch = nativeFetch
  nativeFetch = undefined
  delete document.documentElement.dataset.mock
}
