import { useCallback, useEffect, useState } from 'react'

const KEY = 'kow.rail'

function readSaved(): boolean {
  try {
    return localStorage.getItem(KEY) === 'open'
  } catch {
    return false // storage blocked: the choice lasts for this visit
  }
}

/** Sidebar state. `open` is the lock (persisted): a locked rail is wide and pushes the page. `hover` is the pointer
    or keyboard focus being on the rail, which widens it over the page for as long as it stays. `expanded` is either. `animate` turns on after first paint so the saved width does not animate in. */
export function useSidebar() {
  const [open, setOpen] = useState(readSaved)
  const [hover, setHover] = useState(false)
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

  return { open, hover, expanded: open || hover, setHover, animate, toggle }
}
