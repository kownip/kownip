import { Icon, type IconProps } from './Icon'

/** Three rows, each with a dot: every item, in a list. */
export function ListIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M7.5 5.5h9M7.5 10h9M7.5 14.5h9" />
      <path d="M3.5 5.5h.01M3.5 10h.01M3.5 14.5h.01" />
    </Icon>
  )
}
