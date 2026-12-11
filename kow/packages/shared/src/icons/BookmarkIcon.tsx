import { Icon, type IconProps } from './Icon'

/** Monitored: a bookmark ribbon with a notch at the foot. */
export function BookmarkIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M6 2.5h8a1 1 0 0 1 1 1v13.5l-5-3.6-5 3.6V3.5a1 1 0 0 1 1-1z" />
    </Icon>
  )
}
