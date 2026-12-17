import { useState } from 'react'

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b)

/** The edits of one form over the saved values. What the person has not touched follows the saved values, so a change
    made elsewhere (the speed limit in the status strip) shows here too. `dirty` is whether an edit differs from what
    is saved; `reset` drops every edit. */
export function useDraft<T extends object>(saved: T) {
  const [edits, setEdits] = useState<Partial<T>>({})
  const value = { ...saved, ...edits } as T
  const dirty = (Object.keys(edits) as (keyof T)[]).some((key) => !same(edits[key], saved[key]))
  return {
    value,
    dirty,
    set: (patch: Partial<T>) => setEdits((now) => ({ ...now, ...patch })),
    reset: () => setEdits({}),
  }
}
