import { Icon, type IconProps } from './Icon'

/** A clock face inside an arrow that turns back: what happened before. */
export function HistoryIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3.5 10a6.5 6.5 0 1 0 1.9-4.6" />
      <path d="M3.5 3.5v3h3" />
      <path d="M10 6.5V10l2.5 1.5" />
    </Icon>
  )
}
