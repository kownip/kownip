import { Icon, type IconProps } from './Icon'

/** Two chevrons pointing left: "collapse". The side rail's toggle turns it half a turn when the side rail is
 *  collapsed so they point right ("expand"); Sidebar.css does the turning. */
export function CollapseIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="m10.5 5-5 5 5 5" />
      <path d="m15.5 5-5 5 5 5" />
    </Icon>
  )
}
