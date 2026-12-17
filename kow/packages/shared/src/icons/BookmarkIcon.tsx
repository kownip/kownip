import { Icon, type IconProps } from './Icon'

/** Monitored: a bookmark ribbon with a notch at the foot. Solid with `filled` (the episode table's Monitored column). */
export function BookmarkIcon({ filled, ...props }: IconProps & { filled?: boolean }) {
  return (
    <Icon {...(filled ? { fill: 'currentColor' } : {})} {...props}>
      <path d="M6 2.5h8a1 1 0 0 1 1 1v13.5l-5-3.6-5 3.6V3.5a1 1 0 0 1 1-1z" />
    </Icon>
  )
}
