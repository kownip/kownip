import { Icon, type IconProps } from './Icon'

/** Apps that sign in through this server: a door frame with an arrow going in. */
export function AppsIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8.5 3.5h-3A1.5 1.5 0 0 0 4 5v10a1.5 1.5 0 0 0 1.5 1.5h3" />
      <path d="M8 10h8.5M13.5 7l3 3-3 3" />
    </Icon>
  )
}
