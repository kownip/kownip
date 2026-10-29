import { Icon, type IconProps } from './Icon'

/** A padlock for the rail's lock: closed while the rail is pinned open, its shackle lifted while the rail may
 *  collapse. The body stays still; Sidebar.css moves the shackle (and its class), so the control never shifts. */
export function LockIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="5" y="9" width="10" height="8" rx="2" />
      <g className="shackle">
        <path d="M7.5 9V7.5a2.5 2.5 0 0 1 5 0V9" />
      </g>
    </Icon>
  )
}
