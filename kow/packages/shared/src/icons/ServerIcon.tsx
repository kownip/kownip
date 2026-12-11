import { Icon, type IconProps } from './Icon'

/** Two stacked units with a light each: a moss server. */
export function ServerIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3" y="3.5" width="14" height="5.5" rx="1.5" />
      <rect x="3" y="11" width="14" height="5.5" rx="1.5" />
      <path d="M6.5 6.25h.01M6.5 13.75h.01" />
    </Icon>
  )
}
