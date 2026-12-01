import { useState } from 'react'
import './Avatar.css'

/** A person's round picture: the photo at `src`, or the person's initials when there is no photo or it fails to
    load. The photo loads lazily, so a long row of people fetches only the discs in view. */
export function Avatar({ name, src }: { name: string; src?: string | null }) {
  const [failed, setFailed] = useState<string | null>(null)
  const initials = name.split(/\s+/).filter(Boolean).map((w) => w[0]).slice(0, 2).join('').toUpperCase() || '?'
  const photo = src && src !== failed ? src : undefined
  return (
    <span className="avatar-disc">
      {photo ? <img src={photo} alt="" loading="lazy" decoding="async" onError={() => setFailed(photo)} /> : initials}
    </span>
  )
}
