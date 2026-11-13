import { useCallback, useState } from 'react'

/** A value kept in this browser's localStorage under `key` (JSON). Storage that is blocked or holds something
    unreadable falls back to `initial`, and a choice then lasts for the visit only. */
export function useStored<T>(key: string, initial: T): [T, (next: T | ((previous: T) => T)) => void] {
  const [value, setValue] = useState<T>(() => {
    try {
      const saved = localStorage.getItem(key)
      return saved === null ? initial : (JSON.parse(saved) as T)
    } catch {
      return initial
    }
  })
  const set = useCallback((next: T | ((previous: T) => T)) => {
    setValue((previous) => {
      const resolved = typeof next === 'function' ? (next as (previous: T) => T)(previous) : next
      try {
        localStorage.setItem(key, JSON.stringify(resolved))
      } catch {
        // storage blocked
      }
      return resolved
    })
  }, [key])
  return [value, set]
}
