import { Icon, type IconProps } from './Icon'

/** Three columns on a baseline: figures over time (the admin Insights page). */
export function InsightsIcon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3 17h14" />
      <path d="M5.5 14v-3M10 14V6M14.5 14V9" />
    </Icon>
  )
}
