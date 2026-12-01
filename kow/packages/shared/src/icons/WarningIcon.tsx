import { Icon, type IconProps } from './Icon'

/** A triangle with an exclamation mark: something needs attention (a stalled or failed download). */
export function WarningIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8.7 3.8a1.5 1.5 0 0 1 2.6 0l5.9 10.4a1.5 1.5 0 0 1-1.3 2.3H4.1a1.5 1.5 0 0 1-1.3-2.3z" />
      <path d="M10 8v3.2M10 13.9v.1" />
    </Icon>
  )
}
