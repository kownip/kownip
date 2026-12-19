import { useSyncExternalStore } from 'react'
import { localDay, type Day } from './model'

// One clock for every reader: each poster card of a library asks for the day (its menu holds the calendar entry).
const listeners = new Set<() => void>()
let clock: ReturnType<typeof setInterval> | undefined

function subscribe(listener: () => void) {
  listeners.add(listener)
  clock ??= setInterval(() => listeners.forEach((tell) => tell()), 60_000)
  return () => {
    listeners.delete(listener)
    if (listeners.size) return
    clearInterval(clock)
    clock = undefined
  }
}

/** The viewer's date. A page that stays open over midnight moves to the new day. */
export const useToday = (): Day => useSyncExternalStore(subscribe, () => localDay(new Date()))
