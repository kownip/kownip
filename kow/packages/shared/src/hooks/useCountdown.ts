import { useEffect, useEffectEvent, useRef, useState } from 'react'

/** How often the time left is read. The number changes once a second, so this is how late it can show. */
const READ_MS = 250

/** Seconds left of `totalSecs`, counted from the mount, then `onZero` once. It counts to a point in time, so it goes on
    while the page is hidden: a page that comes back after that point calls `onZero` at once. `running` false stops it for
    good (the person answered). */
export function useCountdown(totalSecs: number, onZero: () => void, running = true): number {
  const [left, setLeft] = useState(totalSecs)
  const deadline = useRef<number | undefined>(undefined)
  const zero = useEffectEvent(onZero)
  useEffect(() => {
    if (!running) return
    const end = (deadline.current ??= performance.now() + totalSecs * 1000)
    const t = window.setInterval(() => {
      const now = Math.max(0, Math.ceil((end - performance.now()) / 1000))
      setLeft(now)
      if (now > 0) return
      window.clearInterval(t)
      zero()
    }, READ_MS)
    return () => window.clearInterval(t)
  }, [running, totalSecs])
  return left
}
