import { Icon, type IconProps } from './Icon'

/** A group: two squares that overlap. */
export function GroupIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3" y="3" width="9" height="9" rx="1.5" />
      <rect x="8" y="8" width="9" height="9" rx="1.5" />
    </Icon>
  )
}
