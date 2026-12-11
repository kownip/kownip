import { Icon, type IconProps } from './Icon'

/** A speech bubble with an exclamation mark: errors people sent to the admin. */
export function IssuesIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.5 4h11A1.5 1.5 0 0 1 17 5.5v7a1.5 1.5 0 0 1-1.5 1.5H9.5L6 17v-3H4.5A1.5 1.5 0 0 1 3 12.5v-7A1.5 1.5 0 0 1 4.5 4z" />
      <path d="M10 6.8v3M10 11.9v.1" />
    </Icon>
  )
}
