import { useEffect, useState } from 'react'

/** The current time, refreshed on an interval, so relative times and elapsed clocks stay honest. */
export function useNow(everyMs = 30000) {
  const [now, setNow] = useState(() => new Date())
  useEffect(() => {
    const t = setInterval(() => setNow(new Date()), everyMs)
    return () => clearInterval(t)
  }, [everyMs])
  return now
}
