import './Avatar.css'

/** The account's round picture. The server keeps no profile picture yet, so without `src` it shows the
    person's initials; pass `src` once there is one. */
export function Avatar({ name, src }: { name: string; src?: string | null }) {
  const initials = name.split(/\s+/).filter(Boolean).map((w) => w[0]).slice(0, 2).join('').toUpperCase() || '?'
  return (
    <span className="avatar-disc">
      {src ? <img src={src} alt="" /> : initials}
    </span>
  )
}
