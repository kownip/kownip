import { Icon, type IconProps } from './Icon'

/** Join: an arrow going in through a door. The mirror of SignOutIcon. */
export function JoinIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M12 3.5h2a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-2" />
      <path d="M8.5 6.5 12 10l-3.5 3.5M12 10H4" />
    </Icon>
  )
}
