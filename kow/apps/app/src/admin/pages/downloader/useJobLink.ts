import { useEffect, useRef, useState } from 'react'
import { scrollBehavior } from '@kow/shared'

/** How long a row that a link names stays lit. */
const LIT_MS = 2400

/** A link names a job (`?job=<id>`): once its row is in the table, scroll to it and light it for a moment (`lit` is its id),
    and call `onFound`. A later poll with the same link does nothing. */
export function useJobLink(job: string | undefined, found: boolean, onFound?: (id: string) => void) {
  const [lit, setLit] = useState<string>()
  const done = useRef<string>(undefined)
  const found_ = useRef(onFound)
  useEffect(() => { found_.current = onFound })
  useEffect(() => {
    if (!job || !found || done.current === job) return
    done.current = job
    found_.current?.(job)
    setLit(job)
    document.querySelector(`tr[data-row="${CSS.escape(job)}"]`)?.scrollIntoView({ behavior: scrollBehavior(), block: 'center' })
    const timer = window.setTimeout(() => setLit(undefined), LIT_MS)
    return () => window.clearTimeout(timer)
  }, [job, found])
  return lit
}
