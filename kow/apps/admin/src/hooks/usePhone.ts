import { useSyncExternalStore } from 'react'

const QUERY = '(max-width: 860px)'

const subscribe = (notify: () => void) => {
  const list = window.matchMedia?.(QUERY)
  list?.addEventListener('change', notify)
  return () => list?.removeEventListener('change', notify)
}

/** True at phone width (860px and below), following resizes. False where matchMedia is missing. */
export function usePhone(): boolean {
  return useSyncExternalStore(subscribe, () => window.matchMedia?.(QUERY).matches ?? false, () => false)
}
