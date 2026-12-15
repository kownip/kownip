import { Icon, type IconProps } from './Icon'

/** A wall calendar: a span of days (the range of the Insights and Playback pages). */
export function CalendarIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="3.5" y="4.5" width="13" height="12" rx="2" />
      <path d="M3.5 8.5h13M7 2.75v3.5M13 2.75v3.5" />
    </Icon>
  )
}
