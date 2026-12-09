import { useCallback, useEffect, useState } from 'react'
import { defineTextKey, useStored } from '../storage'
import { STORAGE_KEYS } from '../storageKeys'

/** Whether the wide side rail is open: it is, unless the person collapsed it. Stored as 'open' or 'closed'. */
const RAIL = defineTextKey(STORAGE_KEYS.rail, true, (v) => v !== 'closed', (open) => (open ? 'open' : 'closed'))

/** Sidebar state: `open` is the wide side rail (persisted). `animate` turns on after first paint so the saved width does not animate in. */
export function useSidebar() {
  const [open, setOpen] = useStored(RAIL)
  const [animate, setAnimate] = useState(false)

  useEffect(() => {
    let id2 = 0
    const id1 = requestAnimationFrame(() => {
      id2 = requestAnimationFrame(() => setAnimate(true))
    })
    return () => {
      cancelAnimationFrame(id1)
      cancelAnimationFrame(id2)
    }
  }, [])

  const toggle = useCallback(() => setOpen((previous) => !previous), [setOpen])

  return { open, animate, toggle }
}
