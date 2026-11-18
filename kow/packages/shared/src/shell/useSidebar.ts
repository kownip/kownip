import { useCallback, useEffect, useState } from 'react'

const KEY = 'kow.rail'

function readSaved(): boolean {
  try {
    return localStorage.getItem(KEY) !== 'closed' // expanded unless the user collapsed it
  } catch {
    return true // storage blocked: the choice lasts for this visit
  }
}

/** Sidebar state: `open` is the wide side rail (persisted). `animate` turns on after first paint so the saved width does not animate in. */
export function useSidebar() {
  const [open, setOpen] = useState(readSaved)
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

  const toggle = useCallback(() => {
    setOpen((prev) => {
      const next = !prev
      try {
        localStorage.setItem(KEY, next ? 'open' : 'closed')
      } catch {
        // storage blocked
      }
      return next
    })
  }, [])

  return { open, animate, toggle }
}
