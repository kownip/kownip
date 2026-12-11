import { Icon, type IconProps } from './Icon'

/** A clock face: something waits (a request for approval, a download in the queue). */
export function ClockIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="10" cy="10" r="7" />
      <path d="M10 6.5V10l2.5 1.5" />
    </Icon>
  )
}
