import { Icon, type IconProps } from './Icon'

/** A list with a tick on its first row: the releases found, and the one that was picked. */
export function ReleasesIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M9 5.5h8M9 10h8M9 14.5h8" />
      <path d="M3 5.5l1.25 1.25L6.5 4.5M3.5 10h2M3.5 14.5h2" />
    </Icon>
  )
}
