import { useSyncExternalStore } from 'react'

/** The phone layout's width (the phone top bar, the client's tab bar, More). The older 860px phone rules stay above it. */
export const PHONE_QUERY = '(max-width: 760px)'

const subscribe = (notify: () => void) => {
  const list = window.matchMedia?.(PHONE_QUERY)
  list?.addEventListener('change', notify)
  return () => list?.removeEventListener('change', notify)
}

/** True at 760px and below, following resizes. False where matchMedia is missing. */
export function usePhoneLayout(): boolean {
  return useSyncExternalStore(subscribe, () => window.matchMedia?.(PHONE_QUERY).matches ?? false, () => false)
}
