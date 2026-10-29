import { useEffect, useRef, useState } from 'react'

/** Which of the elements with these ids is the one being read: the first, in page order, that
    crosses the band just under the fixed header. `offset` is that header's height in px. Returns
    null until one does, and always null where IntersectionObserver is missing. */
export function useScrollSpy(ids: string[], offset: number): [string | null, (id: string) => void] {
  const [active, setActive] = useState<string | null>(null)
  const key = ids.join('\n')
  const visible = useRef(new Set<string>())

  useEffect(() => {
    if (typeof IntersectionObserver === 'undefined') return
    const list = key ? key.split('\n') : []
    const seen = visible.current
    seen.clear()
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) seen.add(entry.target.id)
          else seen.delete(entry.target.id)
        }
        const first = list.find((id) => seen.has(id))
        if (first) setActive(first)
      },
      { rootMargin: `-${offset}px 0px -65% 0px` },
    )
    for (const id of list) {
      const el = document.getElementById(id)
      if (el) observer.observe(el)
    }
    return () => observer.disconnect()
  }, [key, offset])

  return [active, setActive]
}
