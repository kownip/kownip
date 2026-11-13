import { Icon, type IconProps } from './Icon'

/** A grid with a header row: the table view. */
export function ViewTableIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3" y="4" width="14" height="12" rx="2" />
      <path d="M3 8.5h14M3 12.25h14M8 8.5V16" />
    </Icon>
  )
}
