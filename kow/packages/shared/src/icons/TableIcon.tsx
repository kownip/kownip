import { Icon, type IconProps } from './Icon'

/** A table with a header row: the compact list. */
export function TableIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.5" y="3.5" width="15" height="13" rx="2" />
      <path d="M2.5 8h15M2.5 12h15M7.5 8v8.5" />
    </Icon>
  )
}
