// After moss is upgraded, an open tab still names the old build's chunks, and the server no longer has them.
// Importing one fails, and the import cannot be retried: only a reload gets the new build. The guard stops a
// reload loop when the failure has another cause (the server is down, a chunk is really missing).

const GUARD_KEY = 'kow:stale-build-reload'
/** After a reload for a new build, no second one for this long. */
export const RELOAD_GUARD_MS = 10_000

/** Reloads the page to get the new build, unless it did so in the last `RELOAD_GUARD_MS`. Without session storage
    it does not reload, because it could not stop a loop. Returns whether it reloaded. */
export function reloadForNewBuild(
  now = Date.now(),
  storage: Storage | null = globalThis.sessionStorage ?? null,
  reload: () => void = () => window.location.reload(),
): boolean {
  try {
    if (!storage) return false
    const last = Number(storage.getItem(GUARD_KEY))
    if (Number.isFinite(last) && last > 0 && now - last < RELOAD_GUARD_MS) return false
    storage.setItem(GUARD_KEY, String(now))
  } catch {
    return false
  }
  reload()
  return true
}

/** Reloads once when Vite cannot load a chunk or its preloads. The error still goes on, so with the guard in force
    the error boundary shows it. */
export function installStaleBuildReload(target: Window = window) {
  target.addEventListener('vite:preloadError', () => {
    reloadForNewBuild()
  })
}
