import { Icon, type IconProps } from './Icon'

/** A page split into a header and two columns: how a page is laid out. */
export function LayoutIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3" y="3" width="14" height="14" rx="2" />
      <path d="M3 7.5h14" />
      <path d="M8 7.5V17" />
    </Icon>
  )
}
