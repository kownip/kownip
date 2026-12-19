import { Icon, type IconProps } from './Icon'

/** A header line and three close rows in two columns: the table view. `TableIcon` (a framed grid) is the database. */
export function ViewTableIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.75 3.25h14.5" />
      <path d="M2.75 7.75h3M9.75 7.75h7.5" />
      <path d="M2.75 12.25h3M9.75 12.25h7.5" />
      <path d="M2.75 16.75h3M9.75 16.75h7.5" />
    </Icon>
  )
}
